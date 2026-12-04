#!/usr/bin/env bash
#
# issue 1094 — `runner-sweep` must evict the entry that was least recently
# WRITTEN, not the one whose directory inode is oldest.
#
# The two are different for exactly the entries that hold the most bytes. A
# directory's mtime moves only when an entry is created or removed IN THAT
# DIRECTORY, and a cargo `--target-dir` writes into `<profile>/deps/…` several
# levels down — so a shared fixture group's dir mtime freezes near creation and
# stays there while the group is used every day.
#
# Measured on 2026-09-05 before the fix: eleven of the twenty children of
# `build/cargo-fixtures` were wrong by ~20 days, and the sweep proposed deleting
# `cargo-fixtures/linux` (12.8 GiB, the NATIVE platform group every tier-1 run
# needs, written to the previous day) to reclaim a 60 MiB overrun.
#
# This builds that exact shape and asserts the order, because the failure is
# silent (issue 1353's area coverage is checked at the end, same reason): the sweep reports a successful eviction either way, and what it cost
# only shows up as the next job rebuilding a fixture nobody touched.
set -uo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
sweep="$repo_root/scripts/ci/runner-sweep.sh"
# shellcheck source=scripts/lib/grep-q.sh
. "$repo_root/scripts/lib/grep-q.sh"
. "$repo_root/scripts/lib/git-hook-env.sh"
failures=0
checks=0

ok()   { echo "  [ok]   $1"; checks=$((checks + 1)); }
fail() { echo "  [FAIL] $1" >&2; failures=$((failures + 1)); checks=$((checks + 1)); }

[ -x "$sweep" ] || { echo "FATAL: $sweep missing or not executable" >&2; exit 2; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# A gate may only assert on what it built. The sweep resolves every root it
# measures from the environment first (NROS_ZEPHYR_BUILD_ROOT, NROS_BUILD_ROOT,
# NROS_SWEEP_WORK, RUNNER_WORK, NROS_RUNNER_DIR, ...), so a shell carrying one
# points the sandboxed runs below at the REAL host tree: with
# NROS_ZEPHYR_BUILD_ROOT set, the first run listed every host west build for
# eviction beside the two entries it built, and `check fast` went red on a
# host that exports it. Clear the whole inherited family rather than naming
# members, so a root the sweep learns to read later is cleared too; each run
# below then states only the sandbox values it means.
for _var in $(compgen -e); do
    case "$_var" in NROS_*|RUNNER_*|ZEPHYR_*|SCCACHE_*) unset "$_var" ;; esac
done
unset _var
# The work dir's last fallback is `$HOME/actions-runner/_work`, the real
# runner's. Default it to an empty sandbox dir; a run that models the work
# dir still sets its own.
mkdir -p "$work/no-work"
export NROS_SWEEP_WORK="$work/no-work"
# The free-space clamp (issue 3081) reads the REAL volume the sandbox sits on,
# so its default would make every case below depend on this host's free disk.
# Off here; the cases that test it set it.
export NROS_SWEEP_FIXTURES_FREE_RESERVE_GIB=0
# #5346 — under CI the sweep runs origin/main's copy of itself; these cases test
# THIS copy, so they pin the local rules. The cases that test the switch set it.
export NROS_SWEEP_RULES=local
unset GITHUB_ACTIONS

# Two eviction units, both with an OLD directory mtime, differing only in when
# their contents were last written. `cargo-fixtures` is one of the kinds the
# fixtures area collects, so this exercises the real code path.
fx="$work/build/cargo-fixtures"
mkdir -p "$fx/busy/nros-relwithdebinfo/deps" "$fx/cold/nros-relwithdebinfo/deps"

# ~5 MiB each, so both are worth evicting and the choice is about age alone.
dd if=/dev/zero of="$fx/busy/nros-relwithdebinfo/deps/libbusy.rlib" bs=1M count=5 status=none
dd if=/dev/zero of="$fx/cold/nros-relwithdebinfo/deps/libcold.rlib" bs=1M count=5 status=none

# `busy` was WRITTEN today; `cold` was written 40 days ago. Both directory
# inodes are stamped 40 days old — which is the whole point: before the fix the
# two were indistinguishable, and `busy` sorted first often enough to be deleted.
old="$(date -d '40 days ago' +%Y%m%d%H%M)"
touch -t "$old" "$fx/cold/nros-relwithdebinfo/deps/libcold.rlib"
touch -t "$old" "$fx/busy" "$fx/cold" \
      "$fx/busy/nros-relwithdebinfo" "$fx/cold/nros-relwithdebinfo" \
      "$fx/busy/nros-relwithdebinfo/deps" "$fx/cold/nros-relwithdebinfo/deps"

# The premise, asserted rather than assumed: if the directory mtimes ever stop
# being equal, this fixture no longer models the hazard and a pass means nothing.
if [ "$(stat -c '%Y' "$fx/busy")" = "$(stat -c '%Y' "$fx/cold")" ]; then
    ok "premise: both entries carry the same directory mtime"
else
    fail "premise: the directory mtimes differ, so this no longer models issue 1094"
fi

# A 1 MiB budget against ~10 MiB used: over budget, and one eviction is not
# enough, so the ORDER is what the assertions below read.
out="$(NROS_RUNNER_REPO_ROOT="$work" \
       NROS_SWEEP_BUDGET_FIXTURES_GIB=0 \
       NROS_SWEEP_STATE_DIR="$work/state" \
       "$sweep" --check --disk 2>&1)" || true

busy_line="$(printf '%s\n' "$out" | grep -n 'rm -rf .*/busy' | head -1 | cut -d: -f1)"
cold_line="$(printf '%s\n' "$out" | grep -n 'rm -rf .*/cold' | head -1 | cut -d: -f1)"

# Every eviction the sandboxed run proposes is inside the sandbox. This is the
# assertion that fails when the inherited environment leaks a host root in.
outside="$(printf '%s\n' "$out" | sed -n 's/.*rm -rf \(\/[^ ]*\).*/\1/p' | grep -v "^$work/" || true)"
if [ -z "$outside" ]; then
    ok "the sandboxed sweep proposes no path outside its sandbox"
else
    fail "the sandboxed sweep proposed host paths (an inherited root leaked in):
$(printf '%s\n' "$outside" | head -5)"
fi

if [ -n "$cold_line" ]; then
    ok "the entry whose CONTENT is old is proposed for eviction"
else
    fail "the cold entry was never proposed — the fixtures area did not run:
$out"
fi

if [ -n "$cold_line" ] && [ -n "$busy_line" ]; then
    if [ "$cold_line" -lt "$busy_line" ]; then
        ok "cold is evicted BEFORE busy — ordering follows content, not the inode"
    else
        fail "busy (written today) is evicted before cold (written 40d ago):
$out"
    fi
elif [ -n "$cold_line" ] && [ -z "$busy_line" ]; then
    ok "only the cold entry is proposed; the busy one is left alone"
fi

# And the negative control: with the old rule the two are indistinguishable, so
# assert the helper itself separates them. This is what actually regressed.
newest_busy="$(bash -c 'source "$0"; _newest_mtime "$1"' "$sweep" "$fx/busy" 2>/dev/null | tail -1 || true)"
if [ -z "${newest_busy//[0-9]/}" ] && [ -n "$newest_busy" ]; then
    if [ "$newest_busy" -gt "$(stat -c '%Y' "$fx/busy")" ]; then
        ok "_newest_mtime reports content time, which is newer than the inode"
    else
        fail "_newest_mtime returned the directory's own mtime ($newest_busy)"
    fi
else
    echo "  [skip] _newest_mtime not separately callable (sourcing runs the sweep)"
fi

# --- issue 1353: the caches one level deeper, and what no area holds ----------
#
# `sizes-probe/<rustc-slug>/<key>` and `zephyr-workspace-builds/<line>/build-*`
# were in no area, so the sweep neither evicted nor reported them while they
# were the two largest consumers on a runner that ran out of disk. And a leaf
# build under `examples/` is in no area by design, so it must be REPORTED: the
# sweep printed "done" over 250 GiB it never looked at.
w2="$work/areas"
mkdir -p "$w2/build/sizes-probe/rustc-old/k1" "$w2/build/sizes-probe/rustc-new/k2" \
         "$w2/build/zephyr-workspace-builds/3.7/build-leaf" "$w2/examples/ws/build"
dd if=/dev/zero of="$w2/build/sizes-probe/rustc-old/k1/lib.rlib" bs=1M count=3 status=none
dd if=/dev/zero of="$w2/build/sizes-probe/rustc-new/k2/lib.rlib" bs=1M count=3 status=none
dd if=/dev/zero of="$w2/build/zephyr-workspace-builds/3.7/build-leaf/zephyr.elf" bs=1M count=3 status=none
dd if=/dev/zero of="$w2/examples/ws/build/app.o" bs=1M count=2 status=none
touch -t "$old" "$w2/build/sizes-probe/rustc-old/k1/lib.rlib"
# issue 2840 (c2) -- the shared class build dirs, `fixture-classes/<root>/<key>`:
# in no area when they landed (60 GiB on newslab-118), so never evicted.
mkdir -p "$w2/build/fixture-classes/nros-class/cold" "$w2/build/fixture-classes/nros-class/warm"
dd if=/dev/zero of="$w2/build/fixture-classes/nros-class/cold/lib.rlib" bs=1M count=1 status=none
dd if=/dev/zero of="$w2/build/fixture-classes/nros-class/warm/lib.rlib" bs=1M count=1 status=none
touch -t "$old" "$w2/build/fixture-classes/nros-class/cold/lib.rlib"
# A west build leaf holds thousands of files. `_newest_mtime` listed them into
# `sort | head -1`, and once that listing outgrew the pipe `sort` printed
# `write error` into the job log for every such entry (run 41784686434, 11-04).
# One file per entry never fills the pipe, so the Broken-pipe check below had
# no reach until this.
mkdir -p "$w2/build/zephyr-workspace-builds/3.7/build-leaf/objs"
(cd "$w2/build/zephyr-workspace-builds/3.7/build-leaf/objs" && seq -f 'o%g.obj' 1 6000 | xargs touch)

# SIGPIPE IGNORED, as the job step inherits it: with the default action a
# `sort` writing into a closed pipe dies silently, and only an ignored SIGPIPE
# turns that into the EPIPE + `write error` lines the runner printed. Run with
# the default and this check passes over the defect.
out2="$(NROS_RUNNER_REPO_ROOT="$w2" NROS_BUILD_ROOT="$w2/build" \
        NROS_SWEEP_BUDGET_FIXTURES_GIB=0 NROS_SWEEP_UNBUDGETED_SHOW_MIB=1 \
        NROS_SWEEP_UNBUDGETED_WARN_GIB=0 NROS_SWEEP_STATE_DIR="$w2/state" \
        bash -c 'trap "" PIPE; exec "$@"' sweep "$sweep" --check --disk 2>&1)" || true

old_line="$(printf '%s\n' "$out2" | grep -n 'rm -rf .*/rustc-old/k1' | head -1 | cut -d: -f1)"
new_line="$(printf '%s\n' "$out2" | grep -n 'rm -rf .*/rustc-new/k2' | head -1 | cut -d: -f1)"
if [ -n "$old_line" ] && [ -n "$new_line" ] && [ "$old_line" -lt "$new_line" ]; then
    ok "a sizes-probe key is an eviction unit, and the retired toolchain's goes first"
else
    fail "sizes-probe keys were not evicted oldest-first:
$out2"
fi
cold_line="$(printf '%s\n' "$out2" | grep -n 'rm -rf .*/fixture-classes/nros-class/cold' | head -1 | cut -d: -f1)"
warm_line="$(printf '%s\n' "$out2" | grep -n 'rm -rf .*/fixture-classes/nros-class/warm' | head -1 | cut -d: -f1)"
if [ -n "$cold_line" ] && [ -n "$warm_line" ] && [ "$cold_line" -lt "$warm_line" ] \
   && ! nros_grep_q -E '^ +[0-9.]+ [KMG]iB +.*/fixture-classes' <<<"$out2"; then
    ok "a shared class build dir key is a fixtures eviction unit, coldest first, never unbudgeted"
else
    fail "fixture-classes keys are not fixtures-area units (or still reported unbudgeted):
$out2"
fi
if nros_grep_q 'rm -rf .*/zephyr-workspace-builds/3.7/build-leaf' <<<"$out2"; then
    ok "a west build leaf under zephyr-workspace-builds/<line> is an eviction unit"
else
    fail "the west build leaf was never proposed:
$out2"
fi
if nros_grep_q -E '^ +unbudgeted: 2 MiB in no area' <<<"$out2" \
   && nros_grep_q -E '^ +2 MiB +.*/examples$' <<<"$out2"; then
    ok "the leaf build in no area is reported and named, and no area is counted twice"
else
    fail "unbudgeted report missing, mis-sized or unnamed (want 2 MiB, examples):
$out2"
fi
if nros_grep_q 'is outside every area' <<<"$out2"; then
    ok "unbudgeted space past the warn threshold warns"
else
    fail "no warning at a 0 GiB warn threshold:
$out2"
fi
# phase-591 W4 -- the unbudgeted report must not walk an area a second time:
# it was one `du -d6` over each whole root, i.e. every byte an area had just
# scanned, 9 of the tier-1 sweep's 20 minutes on 241. A `du` shim records
# every invocation; none may name the checkout root or the build root.
mkdir -p "$w2/shim"
real_du="$(command -v du)"
printf '#!/bin/sh\nprintf "%%s\\n" "$*" >> "%s"\nexec "%s" "$@"\n' \
    "$w2/du.log" "$real_du" > "$w2/shim/du"
chmod +x "$w2/shim/du"
: > "$w2/du.log"
PATH="$w2/shim:$PATH" NROS_RUNNER_REPO_ROOT="$w2" NROS_BUILD_ROOT="$w2/build" \
    NROS_SWEEP_BUDGET_FIXTURES_GIB=0 NROS_SWEEP_UNBUDGETED_SHOW_MIB=1 \
    NROS_SWEEP_UNBUDGETED_WARN_GIB=0 NROS_SWEEP_STATE_DIR="$w2/state" \
    "$sweep" --check --disk >/dev/null 2>&1 || true
if [ -s "$w2/du.log" ] \
   && ! grep -qE "(^| )($w2|$w2/build)/?( |\$)" "$w2/du.log"; then
    ok "the unbudgeted report walks only what no area holds (no du over a root)"
else
    fail "a du walked a whole root, re-reading every area:
$(cat "$w2/du.log")"
fi
if nros_grep_q -E 'Broken pipe|sort: write error' <<<"$out2"; then
    fail "sort wrote into a closed pipe:
$out2"
else
    ok "no Broken pipe noise from the eviction listing"
fi

# --- issue 2191: `cargo-sweep` from the store, not only from PATH -------------
#
# The sweep runs as its own workflow step with no `activate.sh`, so the store's
# bin dir is not on PATH there. A `cargo-sweep` installed by `nros setup --tool
# cargo-sweep` must still be found — at its PINNED path, never by listing the
# store — or 127.5 GiB of host target dirs go on being reported and never pruned.
w3="$work/w3"
mkdir -p "$w3/target/debug" "$w3/home/sdk/cargo-sweep/9.9.9-test/bin" \
         "$w3/home/sdk/cargo-sweep/0.0.1-sibling/bin"
printf '[package]\nname = "x"\n' > "$w3/Cargo.toml"
printf '[tool.cargo-sweep]\nversion = "9.9.9-test"\n' > "$w3/nros-sdk-index.toml"
dd if=/dev/zero of="$w3/target/debug/libx.rlib" bs=1M count=1 status=none
# The pinned stub records that it ran; a sibling checkout's pin beside it must
# never be picked (issue 1546).
for v in 9.9.9-test 0.0.1-sibling; do
    printf '#!/bin/sh\necho "%s $*" >> "%s/ran"\necho "Would clean: 1 MiB from x"\n' \
        "$v" "$w3" > "$w3/home/sdk/cargo-sweep/$v/bin/cargo-sweep"
    chmod +x "$w3/home/sdk/cargo-sweep/$v/bin/cargo-sweep"
done
# A host that has its own `cargo-sweep` on PATH would answer for the store.
nopath=""
IFS=: read -ra _dirs <<<"$PATH"
for d in "${_dirs[@]}"; do
    [ -x "$d/cargo-sweep" ] || nopath="${nopath:+$nopath:}$d"
done
out3="$(PATH="$nopath" NROS_HOME="$w3/home" NROS_RUNNER_REPO_ROOT="$w3" \
        NROS_BUILD_ROOT="$w3/build" NROS_SWEEP_STATE_DIR="$w3/state" \
        "$sweep" --check --disk 2>&1)" || true
if [ -f "$w3/ran" ] && nros_grep_q '^9.9.9-test sweep --dry-run --time 21 ' "$w3/ran" \
   && ! nros_grep_q '^0.0.1-sibling' "$w3/ran"; then
    ok "cargo-sweep off PATH is found at the store's pinned path, and only there"
else
    fail "the pinned store cargo-sweep was not the one run (ran: $(cat "$w3/ran" 2>/dev/null)):
$out3"
fi
# Negative control: no store binary, so the area is reported, and the remedy
# names the indexed install rather than an unpinned `cargo binstall`.
rm -rf "$w3/home/sdk/cargo-sweep/9.9.9-test"
out4="$(PATH="$nopath" NROS_HOME="$w3/home" NROS_RUNNER_REPO_ROOT="$w3" \
        NROS_BUILD_ROOT="$w3/build" NROS_SWEEP_STATE_DIR="$w3/state" \
        "$sweep" --check --disk 2>&1)" || true
if nros_grep_q 'NOT pruned' <<<"$out4" \
   && nros_grep_q 'nros setup --tool cargo-sweep' <<<"$out4"; then
    ok "without it, the target dirs are reported and the remedy is \`nros setup --tool cargo-sweep\`"
else
    fail "missing cargo-sweep not reported with the indexed remedy:
$out4"
fi

# --- issue 2191: the workflow step INSTALLS it ---------------------------------
#
# Finding the tool was half the fix. The CI jobs run `just setup <scope>`, which
# never reaches `workspace cargo-tools`, so on the runner nothing installed it
# and the area went on being reported. The workflow's sweep step passes
# --provision: with the tool absent the sweep runs the checkout's CLI (here a
# stub named by NROS_CLI) as `nros setup --tool cargo-sweep`, then prunes with
# what that installed. Real runs, not --check, so every root is in $w3.
printf '#!/bin/sh\necho "nros $*" >> "%s/ran"\nd="%s/home/sdk/cargo-sweep/9.9.9-test/bin"\nmkdir -p "$d"\nprintf "#!/bin/sh\\necho \\"9.9.9-test \\$*\\" >> %s/ran\\necho Cleaned nothing\\n" > "$d/cargo-sweep"\nchmod +x "$d/cargo-sweep"\n' \
    "$w3" "$w3" "$w3" > "$w3/nros-stub"
chmod +x "$w3/nros-stub"
_sweep_w3() {
    PATH="$nopath" NROS_HOME="$w3/home" NROS_RUNNER_REPO_ROOT="$w3" NROS_CLI="$w3/nros-stub" \
        NROS_BUILD_ROOT="$w3/build" NROS_SWEEP_STATE_DIR="$w3/state" NROS_SWEEP_WORK="$w3/work" \
        NROS_ZEPHYR_BUILD_ROOT="" "$sweep" --disk "$@" 2>&1 || true
}
rm -f "$w3/ran"
out5="$(_sweep_w3)"
if [ ! -f "$w3/ran" ] && nros_grep_q 'NOT pruned' <<<"$out5"; then
    ok "without --provision nothing is installed, and the area is reported"
else
    fail "a sweep without --provision installed or ran something (ran: $(cat "$w3/ran" 2>/dev/null)):
$out5"
fi
out6="$(_sweep_w3 --provision --check)"
if [ ! -f "$w3/ran" ] && nros_grep_q '\[would\] nros setup --tool cargo-sweep' <<<"$out6"; then
    ok "--provision under --check names the install and does not run it"
else
    fail "--check ran the install, or did not say it would (ran: $(cat "$w3/ran" 2>/dev/null)):
$out6"
fi
out7="$(_sweep_w3 --provision)"
if [ -f "$w3/ran" ] && nros_grep_q '^nros setup --tool cargo-sweep$' "$w3/ran" \
   && nros_grep_q '^9.9.9-test sweep --time 21 ' "$w3/ran"; then
    ok "--provision installs the indexed cargo-sweep and the same run prunes with it"
else
    fail "--provision did not install then prune (ran: $(cat "$w3/ran" 2>/dev/null)):
$out7"
fi

# --- issue 2191: leaf builds under examples/ are fixture units ------------------
#
# 94.8 GiB of `examples/**` leaf builds sat in no area on newslab-118: reported
# every sweep, reclaimed by none. Each leaf's git-ignored `build*`/`target*`
# dir is now a unit of the fixtures area, evicted oldest-first with the caches;
# `generated/` (a `nros configure` product a build does not recreate) is not, and is
# still counted from four levels down rather than vanishing from the report.
w5="$work/w5"
leaf="$w5/examples/linux/rust/talker"
mkdir -p "$leaf/build" "$leaf/target-zenoh" "$leaf/generated" "$w5/build/cargo-fixtures/coord-a"
(
    nros_clear_inherited_git_env
    export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
    git init -q "$w5"
    printf 'build/\nbuild-*/\ntarget*/\ngenerated/\n' > "$w5/.gitignore"
    printf '[package]\nname = "talker"\n' > "$leaf/Cargo.toml"
    git -C "$w5" add .gitignore examples
    git -C "$w5" -c user.name=t -c user.email=t@t commit -qm leaf
)
dd if=/dev/zero of="$leaf/build/app.o" bs=1M count=2 status=none
dd if=/dev/zero of="$leaf/target-zenoh/libx.rlib" bs=1M count=2 status=none
dd if=/dev/zero of="$leaf/generated/msg.rs" bs=1M count=1 status=none
dd if=/dev/zero of="$w5/build/cargo-fixtures/coord-a/lib.rlib" bs=1M count=2 status=none
touch -t "$old" "$leaf/build/app.o"

out10="$(NROS_RUNNER_REPO_ROOT="$w5" NROS_BUILD_ROOT="$w5/build" \
         NROS_SWEEP_BUDGET_FIXTURES_GIB=0 NROS_SWEEP_UNBUDGETED_SHOW_MIB=1 \
         NROS_SWEEP_STATE_DIR="$w5/state" "$sweep" --check --disk 2>&1)" || true
b_line="$(printf '%s\n' "$out10" | grep -n "rm -rf $leaf/build " | head -1 | cut -d: -f1)"
t_line="$(printf '%s\n' "$out10" | grep -n "rm -rf $leaf/target-zenoh " | head -1 | cut -d: -f1)"
if [ -n "$b_line" ] && [ -n "$t_line" ] && [ "$b_line" -lt "$t_line" ]; then
    ok "a leaf's build and target dirs under examples/ are fixture units, the colder first"
else
    fail "examples/ leaf builds were not evicted as fixture units, oldest first:
$out10"
fi
if nros_grep_q -F -- "rm -rf $leaf/generated" <<<"$out10"; then
    fail "generated/ (a nros configure product) was proposed for eviction:
$out10"
else
    ok "a leaf's generated/ is never evicted"
fi
if nros_grep_q -E '^ +unbudgeted: 1 MiB in no area' <<<"$out10" \
   && nros_grep_q -E "^ +1 MiB +$leaf/generated\$" <<<"$out10"; then
    ok "what sits beside a leaf build is still reported, four levels down"
else
    fail "the leaf's generated/ fell out of the unbudgeted report (want 1 MiB, named):
$out10"
fi

# The DEFAULT fixtures budget is one tier-2 working set, capped at 40% of the
# volume holding the build root. A stub df states the volume size.
mkdir -p "$w5/bin"
printf '#!/bin/sh\necho "Filesystem 1-blocks Used Available Capacity Mounted"\necho "stub $W5_VOL_BYTES 0 $W5_VOL_BYTES 0%% /"\n' > "$w5/bin/df"
chmod +x "$w5/bin/df"
_budget_w5() {
    PATH="$w5/bin:$PATH" W5_VOL_BYTES="$1" NROS_RUNNER_REPO_ROOT="$w5" NROS_BUILD_ROOT="$w5/build" \
        NROS_SWEEP_STATE_DIR="$w5/state" "$sweep" --check --disk 2>&1 || true
}
out11="$(_budget_w5 $((100 * 1024 * 1024 * 1024)))"
out12="$(_budget_w5 $((2048 * 1024 * 1024 * 1024)))"
if nros_grep_q -F 'default budget capped at 40 GiB' <<<"$out11" \
   && nros_grep_q -E '^ +fixtures: .* / 40\.0 GiB budget' <<<"$out11"; then
    ok "on a 100 GiB volume the default fixtures budget is capped at 40%"
else
    fail "no 40% cap on a 100 GiB volume:
$out11"
fi
if nros_grep_q -E '^ +fixtures: .* / 280\.0 GiB budget' <<<"$out12" \
   && ! nros_grep_q -F 'default budget capped' <<<"$out12"; then
    ok "on a 2 TiB volume the default fixtures budget is the 280 GiB working set"
else
    fail "the default fixtures budget on a 2 TiB volume is not 280 GiB:
$out12"
fi

# --- issue 2191: the between-jobs sweep runs where the volumes are -------------
#
# The contained runner's tree lives in the `nros-runner-fixtures` volume, which the
# host cannot see, so `runner-loop-container.sh` sweeps through
# `runner-container.sh --sweep`: a throwaway container from the runner image
# with the job container's volumes. A stub engine stands in for docker — it
# logs its argv and, for the sweep, runs the `-c` script here with the
# container paths pointed at $w4.
w4="$work/w4"
tree4="$w4/work/nano-ros"   # NROS_RUNNER_WORK_DIR stands for the fixture-tree volume (#5203)
mkdir -p "$tree4/.git" "$tree4/scripts/ci" "$w4/src/scripts/ci" "$tree4/scripts/lib" "$w4/src/scripts/lib"
# The sweep asks each tree's own grep helper whether it knows --provision.
cp "$repo_root/scripts/lib/grep-q.sh" "$tree4/scripts/lib/"
cp "$repo_root/scripts/lib/grep-q.sh" "$w4/src/scripts/lib/"
cat > "$w4/engine" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$W4/engine.log"
prev=""
for a in "$@"; do
    if [ "$prev" = "-c" ]; then exec bash -c "$a"; fi
    prev="$a"
done
exit 0
STUB
chmod +x "$w4/engine"
# The tree's own runner-sweep.sh, recording how it was called.
_stub_sweep() { # <path> <with-provision:1|0>
    {
        printf '#!/usr/bin/env bash\n'
        printf 'echo "root=$NROS_RUNNER_REPO_ROOT work=$NROS_SWEEP_WORK args=$*" >> "$W4/swept"\n'
        [ "$2" = 1 ] && printf 'case x in --provision) ;; esac\n'
        printf 'exit 0\n'
    } > "$1"
    chmod +x "$1"
}
_stub_sweep "$tree4/scripts/ci/runner-sweep.sh" 1
_stub_sweep "$w4/src/scripts/ci/runner-sweep.sh" 0
_sweep_w4() {
    W4="$w4" NROS_CONTAINER_ENGINE="$w4/engine" NROS_RUNNER_NAME=t-runner \
        GH_REPO=NEWSLabNTU/nano-ros NROS_RUNNER_WORK_DIR="$w4/work" NROS_SRC="$w4/src" \
        bash "$repo_root/scripts/ci/runner-container.sh" nros-big "$@" 2>&1 || true
}
rm -f "$w4/swept" "$w4/engine.log"
out8="$(_sweep_w4 --sweep)"
if nros_grep_q "^root=$tree4 work=$w4/work args=--disk --provision\$" "$w4/swept" 2>/dev/null; then
    ok "--sweep runs the TREE's own sweep over the tree and the work dir, with --provision"
else
    fail "--sweep did not sweep the tree (swept: $(cat "$w4/swept" 2>/dev/null)):
$out8"
fi
# The bootstrap checkout's script can predate --provision; an older script
# refuses an unknown flag, so it gets --disk alone.
rm -rf "$tree4/.git" "$w4/swept"
out9="$(_sweep_w4 --sweep)"
if nros_grep_q "^root=$w4/src work=$w4/work args=--disk\$" "$w4/swept" 2>/dev/null; then
    ok "with no tree it sweeps the bootstrap checkout, without a flag that script lacks"
else
    fail "no-tree sweep wrong (swept: $(cat "$w4/swept" 2>/dev/null)):
$out9"
fi
# #5346 — both sweeps run origin/main's rules, not the copy at the tree's
# commit: after a release-branch job that copy is the release's, and on
# 2026-12-03 it left 69 GiB unbudgeted that main had budgeted a day earlier.
# A real repository: `origin`'s main carries one sweep, the tree's checked-out
# commit another, and each records which ran.
w6="$work/w6"
mkdir -p "$w6"
_stub_rules() { # <path> <name>
    mkdir -p "$(dirname "$1")"
    {
        printf '#!/usr/bin/env bash\n'
        printf 'echo "rules=%s root=$NROS_RUNNER_REPO_ROOT" >> "$W6/swept"\n' "$2"
        printf 'case x in --provision) ;; esac\n'
        printf 'exit 0\n'
    } > "$1"
    chmod +x "$1"
}
# Every step is `&&`-chained, not `set -e`: a `set -e` here is read
# file-wide by check-set-e-bare-assignment (issue 1249), which then holds the
# bare assignments further down to it.
if ! (
    nros_clear_inherited_git_env
    g() { git -c user.name=t -c user.email=t@t -c init.defaultBranch=main "$@"; }
    g init -q "$w6/origin" &&
    mkdir -p "$w6/origin/scripts/lib" &&
    cp "$repo_root/scripts/lib/current-sweep.sh" "$repo_root/scripts/lib/grep-q.sh" \
       "$repo_root/scripts/lib/git-history.sh" "$repo_root/scripts/lib/deadline.sh" \
       "$w6/origin/scripts/lib/" &&
    _stub_rules "$w6/origin/scripts/ci/runner-sweep.sh" main &&
    g -C "$w6/origin" add -A && g -C "$w6/origin" commit -qm main &&
    # The tree: a clone left on an older "release" commit with its own rules.
    mkdir -p "$w6/work/nano-ros" &&
    g clone -q "$w6/origin" "$w6/work/nano-ros/nros-fixture-tree" &&
    t="$w6/work/nano-ros/nros-fixture-tree" &&
    g -C "$t" checkout -q -b release &&
    _stub_rules "$t/scripts/ci/runner-sweep.sh" release &&
    g -C "$t" commit -qam release
) >/dev/null 2>&1; then
    fail "could not build the #5346 sandbox repositories under $w6"
fi
tree6="$w6/work/nano-ros/nros-fixture-tree"
# #5203: between jobs the tree is read from the fixture volume's home,
# `<home>/<repo>`, which in a job the sibling path links to. Here the home's
# entry links to the sandbox tree, the same tree the in-job case below reads.
mkdir -p "$w6/home" && ln -sfn "$tree6" "$w6/home/nano-ros"
_sweep_w6() {
    W4="$w6" W6="$w6" NROS_CONTAINER_ENGINE="$w4/engine" NROS_RUNNER_NAME=t-runner \
        GH_REPO=NEWSLabNTU/nano-ros NROS_RUNNER_WORK_DIR="$w6/home" NROS_SRC="$w6/src" \
        bash "$repo_root/scripts/ci/runner-container.sh" nros-big --sweep 2>&1 || true
}
rm -f "$w6/swept"
out14="$(_sweep_w6)"
if [ "$(cat "$w6/swept" 2>/dev/null)" = "rules=main root=$w6/home/nano-ros" ]; then
    ok "the between-job sweep runs origin/main's rules over a tree left on another commit"
else
    fail "between-job sweep did not run main's rules (swept: $(cat "$w6/swept" 2>/dev/null)):
$out14"
fi
# The in-job sweep (`fixture-tree.sh sweep`), from a job checkout beside the tree.
mkdir -p "$w6/work/nano-ros/nano-ros"
rm -f "$w6/swept"
# Under CI (GITHUB_ACTIONS=true) this checkout's runner-sweep.sh hands over to
# main's, which is also what the workflows' end-of-job sweep steps get.
out15="$(W6="$w6" GITHUB_ACTIONS=true NROS_SWEEP_RULES= GITHUB_WORKSPACE="$w6/work/nano-ros/nano-ros" \
         bash "$repo_root/scripts/ci/fixture-tree.sh" sweep 2>&1 || true)"
if [ "$(cat "$w6/swept" 2>/dev/null)" = "rules=main root=$tree6" ]; then
    ok "under CI, the in-job sweep runs origin/main's rules too"
else
    fail "in-job sweep did not run main's rules (swept: $(cat "$w6/swept" 2>/dev/null)):
$out15"
fi
# Outside CI the default is this copy's rules, so a developer's edit is what
# their run tests: main's stub must not run.
rm -f "$w6/swept"
out17="$(W6="$w6" NROS_SWEEP_RULES= NROS_RUNNER_REPO_ROOT="$tree6" NROS_BUILD_ROOT="$tree6/build" \
         "$sweep" --check --disk 2>&1 || true)"
if [ ! -s "$w6/swept" ] && ! nros_grep_q 'current-sweep:' <<<"$out17"; then
    ok "outside CI the sweep runs its own rules by default"
else
    fail "outside CI the sweep handed over to origin/main (swept: $(cat "$w6/swept" 2>/dev/null)):
$out17"
fi
# Without origin/main, the tree's own rules, and the log says so.
git -C "$tree6" remote set-url origin "$w6/no-such-origin" >/dev/null 2>&1
rm -f "$w6/swept"
out16="$(_sweep_w6)"
if [ "$(cat "$w6/swept" 2>/dev/null)" = "rules=release root=$w6/home/nano-ros" ] \
   && nros_grep_q "origin/main unreadable" <<<"$out16"; then
    ok "control: origin/main unreadable, the tree's own rules run and the log says so"
else
    fail "fallback wrong (swept: $(cat "$w6/swept" 2>/dev/null)):
$out16"
fi

# Same disk, same confinement as the job container: compare the line that
# creates it (`create`, so the token's env file can go before it starts).
run_line="$(_sweep_w4 --run --check | grep 'would run: .* create ' || true)"
sweep_line="$(grep -- '--entrypoint bash' "$w4/engine.log" | head -1)"
_mounts() { grep -o 'nros-runner-[a-z]*:[^ ]*' <<<"$1" | sort | tr '\n' ' '; }
if [ -n "$run_line" ] && [ -n "$(_mounts "$sweep_line")" ] \
   && [ "$(_mounts "$run_line")" = "$(_mounts "$sweep_line")" ] \
   && nros_grep_q -- '--cap-drop ALL' <<<"$sweep_line" \
   && nros_grep_q -- '--user runner' <<<"$sweep_line"; then
    ok "the sweep container mounts the job container's volumes, confined the same way"
else
    fail "sweep and job containers differ:
  run:   $run_line
  sweep: $sweep_line"
fi

# --- issue 3081: metadata-probe units, and the free-space clamp --------------
#
# `build/metadata-probe/<component>` was in no area (17 GiB on newslab-118). And
# the fixtures area sat at 276.8 of its 280 GiB budget, so nothing was evicted,
# while the volume it shares with the host was down to 910 MiB free.
w5="$work/w5"
mkdir -p "$w5/build/metadata-probe/demo__old" "$w5/build/metadata-probe/demo__new" \
         "$w5/build/cargo-fixtures/grp"
dd if=/dev/zero of="$w5/build/metadata-probe/demo__old/lib.rlib" bs=1M count=1 status=none
dd if=/dev/zero of="$w5/build/metadata-probe/demo__new/lib.rlib" bs=1M count=1 status=none
dd if=/dev/zero of="$w5/build/cargo-fixtures/grp/lib.rlib" bs=1M count=1 status=none
touch -t "$old" "$w5/build/metadata-probe/demo__old/lib.rlib"
_sweep_w5() { # <budget-gib> <reserve-gib>
    NROS_RUNNER_REPO_ROOT="$w5" NROS_BUILD_ROOT="$w5/build" \
        NROS_SWEEP_BUDGET_FIXTURES_GIB="$1" NROS_SWEEP_FIXTURES_FREE_RESERVE_GIB="$2" \
        NROS_SWEEP_UNBUDGETED_SHOW_MIB=1 "$sweep" --check --disk 2>&1 || true
}
out10="$(_sweep_w5 0 0)"
old_line="$(printf '%s\n' "$out10" | grep -n 'rm -rf .*/metadata-probe/demo__old' | head -1 | cut -d: -f1)"
new_line="$(printf '%s\n' "$out10" | grep -n 'rm -rf .*/metadata-probe/demo__new' | head -1 | cut -d: -f1)"
if [ -n "$old_line" ] && [ -n "$new_line" ] && [ "$old_line" -lt "$new_line" ] \
   && ! nros_grep_q -E '^ +[0-9.]+ [KMG]iB +.*/metadata-probe' <<<"$out10"; then
    ok "a metadata-probe component is a fixtures eviction unit, coldest first, never unbudgeted"
else
    fail "metadata-probe components are not fixtures-area units (or still reported unbudgeted):
$out10"
fi

# The clamp. The sandbox sits on a real volume, so the reserve is set ABOVE what
# that volume has free: then nothing may stay, under a budget (1000 GiB) the
# area is nowhere near. 2 GiB of margin absorbs the host's own churn between
# this `df` and the sweep's.
avail_gib="$(df -P -B1G "$w5" | awk 'NR==2 {print $4}')"
out11="$(_sweep_w5 1000 $(( avail_gib + 2 )))"
if nros_grep_q 'free on its volume; keeping' <<<"$out11" \
   && nros_grep_q 'rm -rf .*/metadata-probe/demo__new' <<<"$out11" \
   && nros_grep_q 'rm -rf .*/cargo-fixtures/grp' <<<"$out11"; then
    ok "with less free than the reserve, the area is evicted though it is under its budget"
else
    fail "the free-space reserve did not clamp the fixtures budget:
$out11"
fi
# The negative control: the same run with the clamp off evicts nothing, so the
# eviction above is the clamp's and not the budget's.
out12="$(_sweep_w5 1000 0)"
if ! nros_grep_q 'rm -rf ' <<<"$out12" && ! nros_grep_q 'keeping .* free caps' <<<"$out12"; then
    ok "control: clamp off, under budget, nothing is evicted"
else
    fail "with the clamp off the sweep still evicted or clamped:
$out12"
fi
# And a reserve the volume already satisfies changes nothing.
if [ "$avail_gib" -gt 3 ]; then
    out13="$(_sweep_w5 1000 1)"
    if ! nros_grep_q 'rm -rf ' <<<"$out13"; then
        ok "a reserve the volume already has evicts nothing"
    else
        fail "a satisfied reserve still evicted:
$out13"
    fi
fi

echo ""
if [ "$failures" -eq 0 ]; then
    echo "runner-sweep-eviction-order: $checks check(s) passed"
    exit 0
fi
echo "runner-sweep-eviction-order: $failures of $checks check(s) FAILED" >&2
echo "" >&2
echo "  Evicting by directory mtime deletes the BUSIEST fixture group, because" >&2
echo "  the group that has existed longest has both the oldest inode and the" >&2
echo "  most accumulated bytes (issue 1094)." >&2
exit 1
