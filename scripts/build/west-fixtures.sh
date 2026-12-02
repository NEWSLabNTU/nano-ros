#!/usr/bin/env bash
# Build-stage zephyr west fixtures (issue 0041 — No compilation inside tests).
# `west build` a zephyr bringup fixture into build/west-fixtures/<id>/, stamping
# `.compile-ok`. Tests inspect the build dir (baked artifacts / CMakeCache /
# zephyr.exe) instead of running west at run time.
#
# Gated: skips cleanly (no stamp → test skips/deselects per tier) when west or a
# provisioned Zephyr workspace is unavailable.
set -u

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/../.." && pwd)"
cd "$repo_root"

# RFC-0070 R1/R3 (phase-334 W2.b step 2) — root from the ONE derivation, with
# `NROS_REPO_ROOT` pinned to this script's own repo root so the emitted path is
# byte-identical to the literal it replaces. Paired in the same commit with
# `nros_tests::fixtures::require_west_fixture`, the only reader of this tree.
NROS_REPO_ROOT="$repo_root"
# shellcheck source=scripts/build/build-root.sh
source "$repo_root/scripts/build/build-root.sh"
# shellcheck source=scripts/build/zephyr-toolchain.sh
source "$repo_root/scripts/build/zephyr-toolchain.sh"
# issue 1379 — the ONE spelling of `-DZEPHYR_EXTRA_MODULES`.
# shellcheck source=scripts/lib/zephyr-module.sh
source "$repo_root/scripts/lib/zephyr-module.sh"
# shellcheck source=scripts/build/codegen-fingerprint.sh
source "$repo_root/scripts/build/codegen-fingerprint.sh"   # nros_cli_source_stamp (issue 2439)
# shellcheck source=scripts/build/jobserver-pool.sh
source "$repo_root/scripts/build/jobserver-pool.sh"
# run-matrix 45351389552 -- Zephyr's native_sim runs its runner's make by the
# ABSOLUTE path it cached at configure (`find_program(MAKE make)`), so every
# configure here names the make, as zephyr-fixture-leaves.sh always did. This
# lane named none, cached /usr/bin/make (4.3), and under the fifo pool two
# rows died `invalid --jobserver-auth string`. `--` args make west re-run cmake
# every build, so an existing dir picks the right make up on its next build.
if ! _wf_make="$(nros_configure_make)"; then
    echo "west-fixtures: no make a pooled build can run (see above)" >&2
    exit 1
fi

out_root="$(nros_build_dir "$NROS_KIND_WEST_FIXTURES")"
mkdir -p "$out_root"

# ZEPHYR_BASE: discover the provisioned west workspace through the ONE resolver
# (phase-440 W1 / RFC-0095 D4). This block used to be a `for` loop over the same
# candidates `just/zephyr.just` and `check-tier-preconditions.sh` each spelled
# separately, and the three did not agree: this one was version-BLIND, so a
# `NROS_ZEPHYR_VERSION=4.4` run resolved the 3.7 tree while `just zephyr` used
# the 4.4 sibling, and it let a set-but-not-yet-created `NROS_ZEPHYR_WORKSPACE`
# fall THROUGH to a different tree instead of honouring the override.
# `--absolute` keeps ZEPHYR_BASE the absolute `$repo_root/…` string it was.
if [ -z "${ZEPHYR_BASE:-}" ]; then
    # shellcheck source=scripts/lib/zephyr-workspace.sh
    source "$repo_root/scripts/lib/zephyr-workspace.sh"
    _ws="$(nros_zephyr_ws_resolve_abs "" "$repo_root" || true)"
    if [ -n "$_ws" ]; then
        export ZEPHYR_BASE="$_ws/zephyr"
    fi
fi

# issue 0698 follow-up — the Zephyr venv is this lane's, not the session's.
source "$repo_root/scripts/build/zephyr-python.sh"
nros_zephyr_activate
# Issue 1758 — FATAL, not "skipping" + exit 0. A caller that may legitimately
# lack Zephyr decides that BEFORE invoking this (the zephyr lane's own
# `nros_lane_skip` guard); reaching here means west fixtures were asked for.
if ! command -v west >/dev/null 2>&1; then
    echo "west-fixtures: FAILED — west unavailable (just zephyr setup)" >&2
    exit 1
fi
if [ -z "${ZEPHYR_BASE:-}" ] || [ ! -d "$ZEPHYR_BASE" ]; then
    echo "west-fixtures: FAILED — ZEPHYR_BASE unset/invalid (just zephyr setup)" >&2
    exit 1
fi

# #185 (the #182 guard, west edition) — every west fixture's bake runs the
# `nros` CLI (nros_system_generate / nros_generate_interfaces), so the fixture
# is a function of the CODEGEN TOOL. Stamp the CLI's content hash next to the
# date; `require_west_fixture` compares it and fails loud on a stale-tool
# fixture instead of soft-passing a museum bake (the #185 half-bake red
# herring). A date-only legacy stamp reads as stale — one rebuild refreshes.
west_fixture_stamp() {
    local bld="$1"
    # phase-350 W2 — the BUILDER rides in the stamp. A `west-configure` fixture
    # and a `west-build` one leave different things on disk, and a consumer that
    # cannot tell them apart is how a build-only lane reads as covered (the
    # failure recorded in issue 0537). Optional so an older stamp still parses.
    local builder="${2:-}"
    local nros_bin
    if ! declare -F nros_cli_bin >/dev/null; then
        # shellcheck source=scripts/build/cargo.sh
        source "$repo_root/scripts/build/cargo.sh"
    fi
    # issue 1850 — strictly this checkout's CLI (`NROS_CLI=`, as before).
    nros_bin="$(NROS_CLI= nros_cli_bin --checkout-only --root "$repo_root")" || nros_bin=""
    {
        date -u +%Y-%m-%dT%H:%M:%SZ
        if [ -n "$nros_bin" ]; then
            printf 'tool:nros=%s\n' "$(sha256sum "$nros_bin" | awk '{print $1}')"
        else
            printf 'tool:nros=absent\n'
        fi
        # Issue 2439 -- the key `require_west_fixture` compares (issue 0196:
        # the same input as this lane's `.inputsig`). The binary hash above
        # cannot be that key: the reuse branch re-stamps it, so it vouched for
        # whatever the signature let through.
        if _wfs_ss="$(nros_cli_source_stamp "$repo_root")"; then
            printf 'tool:nros-source-stamp=%s\n' "$_wfs_ss"
        else
            printf 'tool:nros-source-stamp=absent\n'
        fi
        [ -z "$builder" ] || printf 'builder=%s\n' "$builder"
    } > "$bld/.compile-ok"
}

# Issue 0574 — ALSO write the `.inputsig` the compile-check staleness probe
# reads, at the root that probe derives.
#
# These four rows are compile-checks that this lane owns because west needs a
# provisioned Zephyr workspace. `compile-check-fixtures.sh` is the only other
# writer of `.inputsig`, and its builder loop covers `cargo-check cargo-clippy
# cargo-build cross-build cmake-configure cxx-syntax` — not `west-build` / `west-configure`.
# So nothing wrote these, while `check-fixtures-stale.sh` requires them under
# scope `coords` (tier 2) and `all` (tier 3): a COMPLETE, green
# `build-test-fixtures lane=tier2` was followed by `ci-matrix` failing at
# `_lane-gate` before one test ran, and rebuilding could never help. Tier 1
# escaped only because that gate exempts west rows for `SCOPE = native`.
#
# `.compile-ok` (above) is this lane's own stamp and stays — it records the
# BUILDER, which is what makes "configure only" checkable (phase-350 W2). It
# answers a different question from `.inputsig`, which is "built from the
# sources on disk right now".
#
# The signature MUST be computed from the WHOLE record line, because that is
# what `compile-check-stale.sh` passes when it recomputes the expected value —
# hashing a reconstructed 8-field prefix here would read as permanently stale.
write_compile_check_inputsig() {
    local record="$1" id="$2" builder="$3"
    local stamp_dir
    stamp_dir="$(nros_compile_check_stamp_dir "$builder" "$id")"
    mkdir -p "$stamp_dir"
    bash "$repo_root/scripts/build/compile-check-signature.sh" "$record" \
        > "$stamp_dir/.inputsig" 2>/dev/null || rm -f "$stamp_dir/.inputsig"
}

# phase-350 W2 (issue 0536) — the leaf table is `examples/fixtures.toml`, read
# through `fixtures-manifest.py list-compile-checks --builder west-*`.
#
# This used to be two bash arrays (`WEST_FIXTURES`, `SELF_PKG_FIXTURES`), each
# with its own colon-delimited format — a second spelling of a matrix the
# manifest owns (issue 0535), and the reason these four fixtures had no
# coordinate and no `output` anyone could check.
#
# The BUILDER is the contract now:
#
#   west-build      full `west build`; `output` is the image
#   west-configure  `west build --cmake-only`; `output` is `build.ninja`, the
#                   one file CMake writes only when GENERATE succeeded (1627)
#
# Three of the four are `west-configure`. Their consumers read a CMakeCache
# variable or a baked `system_config.h` and never touch an image, so they no
# longer pay for a kernel link. The self-pkg pair in particular used to run a
# link this script itself called doomed, discard the failure, and stamp on a
# file written before the link started.
#
# The stamp records the BUILDER, so "configure only" is a property a consumer
# can read rather than a claim in a comment — and `output` is the gate either
# way, which is what makes the two shapes distinguishable at all.
records="$(python3 "$repo_root/scripts/build/fixtures-manifest.py" \
    list-compile-checks --builder west-build; \
    python3 "$repo_root/scripts/build/fixtures-manifest.py" \
    list-compile-checks --builder west-configure)"

# issue 1536 — `NROS_ZEPHYR_FIXTURE_FILTER` narrows THESE rows too.
#
# It is the Zephyr lane's one narrowing, and `just zephyr build-fixtures` builds
# two record types: the `[[fixture]]` west leaves (`zephyr-fixture-leaves.sh`)
# and these `[[compile_check_fixture]]` rows. The filter reached only the first,
# so there was no way to build ONE of these by id — verifying one cost the whole
# lane — and a lane narrowed to one leaf (live-peer's
# `build-ws-rs-qos-entry-zenoh`) still built all of these and went red on them.
#
# Same variable, same REGEX semantics, same matcher as the leaves'
# (`nros_fixture_filter_selects`, per FIELD — issue 1325), so one pattern means
# one thing across both: here the build dir is `$id` (`west-fixtures/<id>`),
# the source is the west application dir, and the conf slot carries the row's
# `west_extra`.
#
#   NROS_ZEPHYR_FIXTURE_FILTER=zephyr_self_pkg_sibling bash scripts/build/west-fixtures.sh
#
# A filter that selects NONE of these rows exits 3, not 0 — the issue-0406 rule
# (a narrowing that selects nothing must say so) — and 3 rather than 1 so
# `just zephyr build-fixtures` can tell "this half matched nothing" from "this
# half failed", and fail only when NEITHER half matched.
fixture_filter="${NROS_ZEPHYR_FIXTURE_FILTER:-}"
[ -z "$fixture_filter" ] || echo "west-fixtures: filter: $fixture_filter"
# shellcheck source=scripts/lib/fixture-filter.sh
source "$repo_root/scripts/lib/fixture-filter.sh"

# issue 1777 — a Cyclone row's configure needs a host `idlc`, so ASK before
# configuring one, the way the FreeRTOS/ThreadX lanes ask before their Cyclone
# passes. Without this, `west_bringup_zephyr_cyclone_user_config` and
# `west_board_import` (whose board crate defaults `NROS_RMW` to cyclonedds)
# reached their configure on a runner with no idlc and died there, one
# `host Cyclone idlc not found` per row, behind ~1 minute of sync + configure
# each.
#
# WHICH rows: the manifest's DERIVATION of each row's RMW
# (`west_compile_check_rmw` — the conf files / board crate the configure itself
# reads), never a list here. WHERE the idlc is: `nros_host_idlc`, the one probe,
# in the configure's own search order. A SELECTED row whose tool is missing is
# a FAILURE (issue 1758), counted in the tally below like any other — the
# other rows still build.
# shellcheck source=scripts/lib/host-idlc.sh
source "$repo_root/scripts/lib/host-idlc.sh"
# phase-484 W8 — the retired-name cache residue rule (rule 4 only: west owns
# its own toolchain and build-dir choices, so rules 1–3 do not apply here).
source "$repo_root/scripts/build/cmake-cache-guard.sh"
# A failed query is not "no Cyclone rows" (the 1249/1466 shape): fatal.
cyclone_ids=""
for _wf_b in west-build west-configure; do
    if ! _wf_ids="$(python3 "$repo_root/scripts/build/fixtures-manifest.py" \
        list-compile-checks --builder "$_wf_b" --rmw cyclonedds)"; then
        echo "west-fixtures: FAILED — could not derive which $_wf_b rows select cyclonedds (above)" >&2
        exit 1
    fi
    cyclone_ids+="$(printf '%s\n' "$_wf_ids" | cut -d$'\x1f' -f1)"$'\n'
done
host_idlc="$(nros_host_idlc "$repo_root")" || host_idlc=""

n=0
# issue 0700 — see the exit check at the end of the loop.
failed=0
total=0
reused=0
while IFS= read -r record; do
    [ -n "$record" ] || continue
    IFS=$'\x1f' read -r id builder src _pkg _manifest_dir _target _profiles output subdir board extra \
        nros_image zmodules <<< "$record"
    [ -n "$id" ] || continue
    if [ -n "$fixture_filter" ] &&
        ! nros_fixture_filter_selects "$fixture_filter" "$repo_root" \
            "$board" "$id" "$src/$subdir" "$extra"; then
        continue
    fi
    nros_fixture_id_selects "$id" || continue
    total=$((total + 1))
    [ -d "$repo_root/$src" ] || { echo "west-fixtures: src missing: $src" >&2; continue; }
    # Issue 2192 — per Zephyr line (`nros_west_fixture_dir`), not per id.
    bld="$(nros_west_fixture_dir "$id")"
    echo "== west-fixture: $id ($builder, board=${board:-board.cmake}) =="

    # phase-353 W2 (issue 0509) — REUSE an up-to-date build instead of deleting
    # it.
    #
    # `rm -rf "$bld"` ran unconditionally, so this lane had no warm state by
    # construction: every invocation was a cold `west build`. That is what issue
    # 0509 measured as seven consecutive no-op runs each replaying 1244 ninja
    # edges and a 129-crate cargo rebuild of `nros-c`, with byte-identical logs.
    # The lane's own direction list leads with "skip per-leaf prep whose inputs
    # are unchanged"; this is that, at the only place that can decide it.
    #
    # The freshness question was already answered here and thrown away: the
    # signature written below (`write_compile_check_inputsig`) hashes the
    # manifest record, the row's source tree AND the nros CLI's codegen
    # fingerprint. Reading it back is the whole change. Using the SAME signature
    # the test-side probe recomputes is issue 0196's rule — a build-side probe
    # that watches less than the gate lets a museum bake pass.
    #
    # Reuse requires ALL of: an identical signature, the declared `output` still
    # present, and this lane's own `.compile-ok` stamp. Any doubt falls through
    # to the unconditional wipe below, so the failure mode is the old cost, not
    # a stale fixture.
    _wf_sig_dir="$(nros_compile_check_stamp_dir "$builder" "$id")"
    _wf_want="$(bash "$repo_root/scripts/build/compile-check-signature.sh" "$record" 2>/dev/null || true)"
    _wf_have="$(cat "$_wf_sig_dir/.inputsig" 2>/dev/null || true)"
    if [ -n "$_wf_want" ] && [ "$_wf_want" = "$_wf_have" ] &&
        [ -e "$bld/$output" ] && [ -f "$bld/.compile-ok" ]; then
        # RE-STAMP on reuse. `.compile-ok` records the CLI's BINARY hash, and
        # `require_west_fixture` rejects a fixture whose stamp names a different
        # `nros` than the current one. Skipping the build without refreshing it
        # left the old hash in place, so after ANY CLI rebuild the consumer said
        #
        #   West fixture … is STALE — built with a different `nros` CLI
        #
        # PERMANENTLY: the signature still matched, so reuse kept skipping, so
        # the stamp was never rewritten, so rebuilding could not clear it. Three
        # tier-2 tests failed exactly that way.
        #
        # Re-stamping is the honest claim, not a paper-over: the reuse branch is
        # only taken when `.inputsig` matches, and that signature covers the
        # CLI's codegen FINGERPRINT (phase-363) — i.e. what the tool would
        # produce — which is a strictly better question than "is it the same
        # binary". The stamp records the weaker fact, so refresh it to the
        # current tool the signature just vouched for.
        west_fixture_stamp "$bld" "$builder"
        echo "   reused $bld ($output) — inputs unchanged"
        n=$((n + 1))
        reused=$((reused + 1))
        continue
    fi

    if [[ $'\n'"$cyclone_ids" == *$'\n'"$id"$'\n'* ]]; then
        if [ -z "$host_idlc" ]; then
            echo "   FAILED $id — not configured: its image selects rmw=cyclonedds, and" >&2
            echo "   $(nros_host_idlc_missing_reason native "Cyclone west rows")." >&2
            echo "   (The Zephyr lane's own provisioning, \`just zephyr setup\`, runs that nros setup.)" >&2
            failed=$((failed + 1))
            continue
        fi
        echo "   host idlc: $host_idlc"
    fi

    rm -rf "$bld"
    # issue 0533 — resolve each bringup's SystemModel before the west build.
    # The model is a BUILD ARTIFACT (phase-330 W4.a stopped committing them), so
    # a fresh clone has none and `nros_system_generate` fails the configure with
    # "declares system semantics but no SystemModel was found". This lane is
    # invoked with `|| true`, so that failure was INVISIBLE: the build reported
    # success, no stamp was written, and the test failed much later with
    # "fixture binary not prebuilt". Same masking shape as #0510.
    #
    # Sync runs INSIDE the bringup dir, not the workspace root: these fixtures
    # keep their packages at the root rather than under `src/`, which `nros configure`
    # rejects outright — and the shim resolves such a bringup as its OWN
    # workspace (`_nros_system_detect_self_pkg`), so `<bringup>/build/nros/models/`
    # is exactly where the configure looks.
    #
    # issue 1501 — SAY WHY when sync fails. This used to discard sync's output
    # (`>/dev/null 2>&1`) and print one line that named neither the cause nor
    # the remedy, so when both `zephyr_self_pkg` rows became unsyncable
    # (`system.toml` with no `package.xml` — sync scans `src/<pkg>/package.xml`
    # or a root `package.xml` and rejects a dir with neither) the visible
    # failure was the configure's "no SystemModel was found", one tool and one
    # step away from the refusal that explains it.
    #
    # issue 1488 — and then STOP. Saying why is not enough: a failed sync was
    # still followed by the west build it feeds, so the lane's verdict came from
    # the configure's "declares system semantics but no SystemModel was found",
    # five lines about a build artifact standing in for one line about a refused
    # tool. That is the 0510 masking shape the comment above already cites; the
    # `|| echo` only moved one step down when the output started being printed.
    #
    # A sync failure is THIS ROW's failure, counted and reported like any other,
    # through the `failed` tally the loop already keeps — so the exit check at
    # the foot of the file makes it fatal, with or without `set -e` (only
    # `set -u` is in force here). The west build is SKIPPED rather than run and
    # discarded: every dir this loop syncs is a bringup whose model the row's own
    # configure reads (measured over the four west fixture source dirs the five
    # rows share — `board_import_fvp` has none, the other three have exactly one
    # each, and none has a bringup some other row owns), so a configure past a failed
    # sync is a guaranteed refusal for a reason already printed, and paying for
    # it only buries the cause further up the log.
    #
    # `set -e` is not in force here, but the issue-1249 shape still applies:
    # capture the status at the command, never at a later assignment.
    if ! declare -F nros_cli_bin >/dev/null; then
        # shellcheck source=scripts/build/cargo.sh
        source "$repo_root/scripts/build/cargo.sh"
    fi
    _wf_cli="${NROS_CLI_BIN:-$(nros_cli_bin --checkout-only)}"   # issue 1850
    _wf_sync_failed=0
    _wf_bringups=0
    # GitHub #5362 -- WHERE to configure. A row whose packages sit under
    # `src/` (colcon layout) is configured ONCE, at its workspace root: that is
    # the one place every package of the row is in scope. Configured per
    # bringup instead, a bringup is its own workspace, so a `<depend>` on a
    # sibling package and an `entry` naming a sibling west app both resolve to
    # nothing -- which `nros configure` printed and exited 0 on until issue
    # 3087 made an unconfigured image fatal, and then took two rows red. A row
    # without `src/` is a self-package (the bringup IS the package, its own
    # workspace), and keeps the per-bringup configure.
    _wf_config_dirs=()
    if compgen -G "$repo_root/$src/src/*/package.xml" >/dev/null; then
        for _bringup in "$repo_root/$src/src"/*/; do
            [ -f "$_bringup/system.toml" ] && _wf_bringups=$((_wf_bringups + 1))
        done
        [ "$_wf_bringups" -gt 0 ] && _wf_config_dirs+=("$repo_root/$src")
    else
        for _bringup in "$repo_root/$src"/*/; do
            [ -f "$_bringup/system.toml" ] || continue
            _wf_bringups=$((_wf_bringups + 1))
            _wf_config_dirs+=("$_bringup")
        done
    fi
    for _bringup in "${_wf_config_dirs[@]}"; do
        # A row WITH a bringup cannot configure without the tool that resolves
        # it, so an absent CLI is this row's failure too — it used to skip the
        # whole block silently and hand the configure the same missing model.
        if [ ! -x "$_wf_cli" ]; then
            echo "   nros CLI not executable: $_wf_cli" >&2
            echo "   $(basename "$_bringup") declares system semantics, so its SystemModel cannot be resolved." >&2
            echo "   Remedy: just setup-cli   (before fixtures — the fixture stamps key on the CLI, issue 0466)" >&2
            _wf_sync_failed=$((_wf_sync_failed + 1))
            continue
        fi
        _wf_sync_rc=0
        _wf_sync_out="$( cd "$_bringup" && "$_wf_cli" configure 2>&1 )" || _wf_sync_rc=$?
        if [ "$_wf_sync_rc" -ne 0 ]; then
            echo "   nros configure FAILED in $(basename "$_bringup") (rc=$_wf_sync_rc) — this row needs its SystemModel, so the build is SKIPPED rather than left to refuse for want of one:" >&2
            printf '%s\n' "$_wf_sync_out" | sed 's/^/     /' >&2
            _wf_sync_failed=$((_wf_sync_failed + 1))
        fi
    done
    if [ "$_wf_sync_failed" -ne 0 ]; then
        echo "   SKIPPED $id — $_wf_sync_failed of $_wf_bringups bringup(s) did not sync (see above)." >&2
        failed=$((failed + 1))
        continue
    fi
    args=(build -d "$bld")
    [ "$builder" = "west-configure" ] && args+=(--cmake-only)
    [ -n "$board" ] && args+=(-b "$board")
    args+=("$repo_root/$src/$subdir")
    # issue 1458 / issue 1379 — NAME THIS CHECKOUT'S MODULE.
    #
    # A Zephyr image gets the `nros` module from west's project list. Since
    # phase-449 W1 (issue 1258) the manifest project of a provisioned workspace
    # is UNBOUND — a plain directory holding the manifest file and no
    # `zephyr/module.yml` — precisely so one shared store workspace does not
    # bind every checkout on the host to whichever one provisioned it. The
    # other side of that bargain is that every configuring build must name its
    # own module, and this lane never did.
    #
    # On a workspace still bound to a checkout (the developer shape) the module
    # resolves anyway, so the omission is INVISIBLE locally and total on CI:
    # measured in an unbound workspace, all five rows die before the module is
    # reached, on the app's own first line —
    #
    #   prj.conf:1: warning: attempt to assign the value 'y' to the undefined
    #                        symbol NROS
    #   error: Aborting due to Kconfig warnings
    #
    # which names Kconfig, not the module, and is what kept tier 2 out of its
    # cells. Bound-workspace builds are not harmed: the flag names the same
    # tree the manifest would have.
    #
    # `--` always, even for a row with no `west_extra`: the module flag is not
    # optional and `west_board_import` carries no extra of its own.
    args+=(--)
    # Issue 2189 — `west_extra` is whitespace-separated cmake arguments, which
    # is how `fixtures-manifest.py`'s RMW reader already tokenises it. Passed as
    # ONE argument, a row could carry exactly one `-D`, and the image pointer
    # (`-DNROS_IMAGE_SYSTEM_DIR` + `-DNROS_IMAGE`) is two. A `;` list value
    # (`-DCONF_FILE=a.conf;b.conf`) holds no space and stays one argument.
    if [ -n "$extra" ]; then
        read -r -a _wf_extra <<< "$extra"
        args+=("${_wf_extra[@]}")
    fi
    args+=("$(nros_zephyr_module_cmake_arg "$repo_root")" "-DMAKE=$_wf_make")
    # Issue 2811 -- the row's job-fetched modules (`zephyr_modules`, supplied
    # as `<name>=<dir>` in NROS_ZEPHYR_JOB_MODULES; a row whose modules this
    # run does not supply is not listed at all). Zephyr reads
    # `EXTRA_ZEPHYR_MODULES` AHEAD of `ZEPHYR_EXTRA_MODULES` and takes the first
    # it finds (`zephyr_get`, cmake/modules/zephyr_module.cmake), so the value
    # names this checkout's nros module as well: it replaces, not appends.
    module_def=""
    if [ -n "$zmodules" ]; then
        module_def="-DEXTRA_ZEPHYR_MODULES=$(nros_zephyr_module_root "$repo_root")"
        for _wf_m in ${zmodules//,/ }; do
            _wf_dir=""
            for _wf_w in ${NROS_ZEPHYR_JOB_MODULES:-}; do
                [ "${_wf_w%%=*}" = "$_wf_m" ] && _wf_dir="${_wf_w#*=}"
            done
            module_def+=";$_wf_dir"
        done
        echo "   job modules: ${module_def#-D}"
        args+=("$module_def")
    fi
    # issues 0087 + 0698 — native_sim builds with host gcc (no Zephyr SDK); every
    # other board, the FVP board_import entry (empty board → board.cmake)
    # included, names `zephyr` rather than leaving the variant unset, which is
    # what CMake 4 rejects. Shared rule: scripts/build/zephyr-toolchain.sh.
    tc_env=(ZEPHYR_TOOLCHAIN_VARIANT="$(nros_zephyr_toolchain_variant "$board")")
    # issue 1811 — the SDK this Zephyr tree pins, not the registry's highest.
    if ! _sdk_env="$(nros_zephyr_sdk_env "$board" "$ZEPHYR_BASE")"; then
        echo "   SKIPPED $id — no pinned Zephyr SDK for $(nros_zephyr_board_label "$board") (see above)." >&2
        failed=$((failed + 1))
        continue
    fi
    [ -n "$_sdk_env" ] && tc_env+=("$_sdk_env")
    # The stamp gate is `output` EXISTS, for both builders — not west's exit
    # code. A `west-configure` row is expected to stop before linking, and a
    # `west-build` row that exits 0 without its image is not built either. One
    # rule, and it is the row's own declaration.
    #
    # Issue 1627 — the rule holds only if `output` cannot exist unless the
    # build succeeded. For `west-configure` it once named `CMakeCache.txt` or
    # our own `nros-system/system_config.h`, both written BEFORE CMake's
    # generate step, so `No SOURCES given to target: app` and a FATAL idlc
    # error counted as ok. The row now declares `build.ninja`, which the Ninja
    # generator discards when generate fails, and `fixtures-manifest.py
    # validate-compile-checks` refuses any other output for that builder. The
    # fix is to the premise, not a second rule: west's status stays unread.
    nros_cmake_guard_retired_names "$bld"
    nros_cmake_guard_stale_make "$bld"
    if [ -n "$nros_image" ]; then
        # Issue 2436 -- the row's road is `nros build <bringup>:<image>`, so
        # the configure gets exactly what `nros build` hands west: the board,
        # the module, the image statement. The row adds only its build dir and
        # `--cmake-only`, and its `west_extra`; `nros build` routes each
        # native arg to west's zone or cmake's by its own spelling
        # (`split_native_args`), so no second `--`. `--offline`, like every
        # fixture lane's `nros build`.
        bash "$repo_root/scripts/build/warm-offline-cargo.sh"  # root + std deps for an offline build (issue 2560)
        # The image's own graphs (a Rust image's west app among them), through
        # the ONE warm entry every offline driver calls.
        env "${tc_env[@]}" NROS_CLI_BIN="$_wf_cli" bash -c \
            'source "$1/scripts/build/leaf-cache.sh"; repo_root="$1" nros_warm_leaf_cache "$2" "$3"' \
            _ "$repo_root" "$repo_root/$src" "$nros_image"
        nargs=(build "$nros_image" --workspace "$repo_root/$src" --offline -- -d "$bld")
        [ "$builder" = "west-configure" ] && nargs+=(--cmake-only)
        if [ -n "$extra" ]; then
            read -r -a _wf_extra <<< "$extra"
            nargs+=("${_wf_extra[@]}")
        fi
        [ -z "$module_def" ] || nargs+=("$module_def")
        nargs+=("-DMAKE=$_wf_make")
        echo "   nros ${nargs[*]}"
        env "${tc_env[@]}" "$_wf_cli" "${nargs[@]}" || true
    else
        env "${tc_env[@]}" west "${args[@]}" || true
    fi
    if [ -e "$bld/$output" ]; then
        west_fixture_stamp "$bld" "$builder"
        write_compile_check_inputsig "$record" "$id" "$builder"
        echo "   ok $bld ($output)"
        n=$((n + 1))
    else
        echo "   MISSING $output for $id" >&2
        failed=$((failed + 1))
    fi
done <<< "$records"
if { [ -n "$fixture_filter" ] || [ -n "${NROS_FIXTURE_ID:-}" ]; } && [ "$total" -eq 0 ]; then
    echo "west-fixtures: no compile-check row matched $(nros_fixture_narrowing)" >&2
    exit 3
fi
echo "west fixtures: $n/$total ok ($reused reused, $((n - reused)) built)."

# issue 0700 — the class the retired `idf-fixtures.sh` shared, same fix. This printed
# "(no stamp; the test will report)" and exited 0, and `just/zephyr-ci.just`
# wrapped it in `|| true`, so a west fixture that failed to build left a green
# lane and a test failure far away that blamed staleness.
#
# The `west unavailable` / `ZEPHYR_BASE unset` paths above are failures too
# since issue 1758; whether a host may lack Zephyr is the caller's lane scope.
if [ "$failed" -ne 0 ]; then
    echo "west-fixtures: $failed of $total fixture(s) FAILED to build." >&2
    echo "               A fixture build that produces nothing is a build FAILURE," >&2
    echo "               not a skip — the lane cannot promise what it did not build." >&2
    exit 1
fi
