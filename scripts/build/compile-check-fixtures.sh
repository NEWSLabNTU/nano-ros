#!/usr/bin/env bash
# Build-stage "compile-check" fixtures (issue 0034 — No compilation inside tests).
#
# Some tests only need to prove that a small generated/template crate *compiles*
# (e.g. a macro re-export path resolves). Running `cargo check` inside the test
# makes the test wall-clock dominated by compile time → spurious nextest
# timeouts. Instead, this script does the compile in the BUILD stage: it stages
# each template into a gitignored build dir, rewrites `@NROS_REPO_DIR@`
# placeholders to absolute `path =` deps, runs `cargo check`, and on success
# writes a `.compile-ok` stamp the test asserts (via
# `nros_tests::fixtures::require_compile_check`).
#
# Add a `[[compile_check_fixture]]` row to `examples/fixtures.toml` (phase-319 W2).
set -Eeuo pipefail

# Issue 2608 -- a fixture is evidence its image was built as declared, so a
# failed metadata probe (a component left on default sizes) is a red here,
# whatever the caller set.
export NROS_PROBE_FAILURE=refuse

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "$script_dir/../.." && pwd)"
cd "$repo_root"

# shellcheck source=scripts/build/cargo.sh
source "$repo_root/scripts/build/cargo.sh"

# issue 0493 — the ONE CMAKE_PREFIX_PATH derivation (SDK Corrosion). This script
# is where the wiring used to live INLINE, and being the only builder that had
# it is what made one host produce two different cargo target-dir topologies.
# shellcheck source=scripts/build/cmake-prefix.sh
source "$repo_root/scripts/build/cmake-prefix.sh"
# Issue 2421 — `nros_cmake_guard_stale_make` for the persistent cmake build
# dirs below (Unix Makefiles: the cached CMAKE_MAKE_PROGRAM runs the build).
source "$repo_root/scripts/build/cmake-cache-guard.sh"
nros_cmake_export_prefix_path

# RFC-0070 R1/R3 (phase-334 W2.b step 2) — the compile-check family's roots come
# from the ONE derivation, not from a literal. `NROS_REPO_ROOT` is pinned to THIS
# script's own repo root so the emitted path is byte-identical to the
# `<repo>/build/<kind>` literal it replaces even when an inherited
# `NROS_REPO_ROOT`/`NROS_REPO_DIR` names a different checkout (worktrees). Not
# exported: the pool re-invokes this script as a fresh bash, which pins its own.
NROS_REPO_ROOT="$repo_root"
# shellcheck source=scripts/build/build-root.sh
source "$repo_root/scripts/build/build-root.sh"

# issue 1454 — the identity of the launch-resolution toolchain a staged build
# consumed. One spelling, shared with `compile-check-signature.sh` and (through
# the script's runnable form) with the Rust fixture resolver.
# shellcheck source=scripts/build/launch-resolver-identity.sh
source "$repo_root/scripts/build/launch-resolver-identity.sh"
# issue 1844 — the board facts a cross-build row's own cargo command needs.
# shellcheck source=board-facts.sh
source "$repo_root/scripts/build/board-facts.sh"
# shellcheck source=scripts/lib/grep-q.sh
source "$repo_root/scripts/lib/grep-q.sh"
# issue 1926 — `nros_cli_refusal_in`: a verdict is never the CLI declining to run.
# shellcheck source=cli-usable.sh
source "$repo_root/scripts/build/cli-usable.sh"

out_root="$(nros_build_dir "$NROS_KIND_COMPILE_CHECK")"
# Issue 1824 — where the cxx-syntax generation build PLACES the per-build config
# headers (from its own `$OUT_DIR`); `cxx_syntax_check` compiles against them.
cc_placed="$out_root/placed-config-headers"
mkdir -p "$out_root"

# Write a fixture's `.compile-ok` stamp — issue 1454.
#
# The stamp used to be a bare date, i.e. "a build succeeded at some point",
# which is true of a museum artifact too. `--resolver` additionally records
# WHICH launch-resolution toolchain the build consumed, so
# `nros_tests::fixtures::require_compile_check` can compare it against the one
# on disk now and fail loud instead of asserting real codegen evidence produced
# by a parser nobody is running any more.
#
# `--resolver` is passed by the call sites whose build actually ran `nros configure`
# — never blanket, because this line is an ASSERTION: recording a tool a row
# never used would turn the next parser bump into a hard failure for a `cxx-syntax`
# snippet that a C++ compiler alone produced. (The `.inputsig` signature takes
# the opposite trade for the same fact; see the note there.)
#
# A stamp with NO resolver line is "nothing recorded", which the reader treats
# as unjudgeable rather than stale: every stamp on disk predating this change is
# that, and the `.inputsig` edge is what calls those stale.
nros_write_compile_ok() {
    local dir="$1" want_resolver="${2:-}"
    {
        date -u +%Y-%m-%dT%H:%M:%SZ
        if [ "$want_resolver" = "--resolver" ]; then
            printf 'tool:nros-launch-resolve=%s\n' \
                "$(nros_launch_resolver_identity "$repo_root" || echo absent)"
        fi
    } > "$dir/.compile-ok"
}

# Per-row OVERLAYS are FILES, never text in this script — issue 1656.
#
# A row that is "the template with a different X" keeps X under the template's
# own `cases/<id>/`, laid out like the tree it overlays
# (`cases/main_macro_form1/src/demo_entry/src/main.rs.case`). Staging copies it over
# the template and then drops `cases/`, so the staged build never sees the
# other rows' overlays.
#
# The reason is the signature, not tidiness: `.inputsig` hashes the row's `dir`
# (`compile-check-signature.sh`) and never this script, so the `post_stage`
# `printf`/`sed` rewrites that lived here were invisible to it — editing one
# left its row reading FRESH. Under `cases/` the overlay is inside `dir`, so it
# is an input like every other file there. (The cmake verdict rows already kept
# their cases as files, `cases/<id>.cmake`; those are flat FILES the project
# itself reads, so a `cases/` holding no subdirectory is left alone.)
#
# Every overlay file is stored as `<path>.case` and staged as `<path>`. The
# suffix keeps the tree's by-NAME scanners off them: a misuse row's
# `system.toml` names a board that does not exist ON PURPOSE, and a drift row's
# `nros-platform.toml` names a source path that does not exist on purpose —
# neither is a real system or descriptor, and gates that find every
# `system.toml` / `nros-platform.toml` in the index must not read them as one.
# A file under `cases/<id>/` WITHOUT the suffix is refused, so there is one
# spelling, not two.
apply_case_overlay() {
    local id="$1" staged="$2" src rel
    [ -d "$staged/cases" ] || return 0
    if [ -d "$staged/cases/$id" ]; then
        while IFS= read -r -d '' src; do
            rel="${src#"$staged/cases/$id/"}"
            case "$rel" in
                *.case) ;;
                *) echo "compile-check: $id: overlay file cases/$id/$rel lacks the .case suffix" >&2
                   return 2 ;;
            esac
            mkdir -p "$(dirname "$staged/${rel%.case}")"
            cp "$src" "$staged/${rel%.case}"
        done < <(find "$staged/cases/$id" -type f -print0)
    fi
    # Any overlay subdirectory means this `cases/` is the overlay table, not a
    # file set the project reads: drop it so no row builds a sibling's case.
    if compgen -G "$staged/cases/*/" >/dev/null; then
        rm -rf "$staged/cases"
    fi
}

# issue 1656 / 0501 — the staged rows of ONE template share one cargo target
# dir, so their dependency graph (every nros crate, every registry crate) is
# built ONCE instead of once per row (measured: five `n9_workspace` verdict rows
# were 729 MB each, 3.6 GB for one graph).
#
# Issue 0501 is why sharing needs the version stamp below: cargo identifies a
# workspace member by name + version + its path RELATIVE to the workspace root,
# which is identical in every staged copy, so without it the first row to check
# `demo_entry` successfully made every later row's check fresh — a misuse
# "compiled". Each member gets `+<row>` build metadata: distinct units per row,
# the external graph (reached through absolute `path =` deps) shared.
#
# Only rows whose stamp is the verdict/stamp itself share (`cargo-check`,
# `cargo-clippy`, `cargo-check-verdict`). `cargo-build` rows keep a private
# `target/` because the tests run the binary at `<row>/target/debug/…`.
#
# The stamp makes the MEMBERS distinct and nothing else, so a template whose
# rows differ in an input of an EXTERNAL crate must not share: its overlay
# changes what a dependency's build script reads, and a shared unit could carry
# one row's build-script result into another's verdict (0501's shape, one crate
# down). Such a template says so with a `.private-target-dir` file, and each of
# its rows gets a target dir of its own. (`zpico_drift_gate` was the one user —
# its rows differed only in the descriptor `zpico-sys/build.rs` read — until
# phase-349 W2b made its negative control a unit test in `nros-zpico-build`.)
#
# Both kinds live OUTSIDE the row dir, which `stage_tree` deletes on every
# build: a target dir inside it made every rebuild a cold one.
_cc_target_dir() {
    local dir="$1" staged="$2"
    local key="${dir//\//_}"
    if [ -e "$repo_root/$dir/.private-target-dir" ]; then
        key="$key@${staged##*/}"
    fi
    printf '%s/.shared-target/%s\n' "$out_root" "$key"
}

_cc_stamp_member_versions() {
    local id="$1" staged="$2" meta manifest
    meta="${id//_/-}"
    while IFS= read -r -d '' manifest; do
        python3 - "$manifest" "$meta" <<'PYSTAMP'
import re, sys
path, meta = sys.argv[1], sys.argv[2]
text = open(path, encoding="utf-8").read()
out, in_pkg, done = [], False, False
for line in text.splitlines(keepends=True):
    head = line.strip()
    if head.startswith("["):
        in_pkg = head == "[package]"
    m = re.match(r'^(\s*version\s*=\s*")([^"+]+)(")', line) if in_pkg and not done else None
    if m:
        line = f"{m.group(1)}{m.group(2)}+{meta}{m.group(3)}{line[m.end():]}"
        done = True
    out.append(line)
open(path, "w", encoding="utf-8").writelines(out)
PYSTAMP
    done < <(find "$staged" -name Cargo.toml -not -path '*/target/*' -print0)
}

# Concatenate the shared target dir's dep-info into the row's own dir, so the
# `.inputsig` closure (`dep-closure.py` reads `*.d` under the ROW dir) still
# sees what the build read. A UNION over every row sharing the dir — wider than
# this row's own closure, never narrower, which is the safe direction.
_cc_copy_shared_depinfo() {
    local shared="$1" staged="$2" f
    : > "$staged/shared-target.d"
    while IFS= read -r -d '' f; do
        cat "$f" >> "$staged/shared-target.d"
        printf '\n' >> "$staged/shared-target.d"
    done < <(find "$shared" -name '*.d' -print0 2>/dev/null)
}

# Build fixtures (id : src): same staging, but `cargo build -p demo_entry`
# producing a runnable binary at build/compile-check/<id>/target/debug/demo_entry
# that the test executes (e.g. boot/run-tier assertions). The compile is still
# the build stage; the test runs the prebuilt binary.

# Set by `stage_tree` to `--resolver` when this row's staging resolved a
# bringup, and to the empty string when it did not. Read by the `.compile-ok`
# write sites below (issue 1454). Cleared on every entry, so one row's answer
# can never be recorded against the next.
_cc_resolver_arg=""

# Rows whose build must NOT run `nros configure` — issue 1620.
#
# `stage_tree` syncs any staged tree with a `package.xml`, because that is what a
# user build does. Two kinds of row ask a different question and would be
# answered wrongly by a sync:
#
#   * `main_macro_resolves_from_inputs` asserts the macro resolves the model
#     from `system.toml` + the launch file ITSELF when no build system produced
#     one (issue 0414). A sync is exactly the build system it must not have.
#   * the `main_macro_misuse_*` verdicts reproduce a plain `cargo check` of a
#     misused entry. `unknown_board` would make the SYNC refuse first, so the
#     row would record nros's refusal instead of the macro's diagnostic.
_cc_row_skips_sync() {
    case "$1" in
        main_macro_resolves_from_inputs | main_macro_misuse_*) return 0 ;;
        *) return 1 ;;
    esac
}

# Rows whose build runs `nros-launch-resolve` OUTSIDE `nros configure` — issue 1454's
# stamp question, asked of a row that skips the sync. The macro resolves the
# bringup itself here, so the stamp must name the resolver all the same.
_cc_row_resolves_in_macro() {
    case "$1" in
        main_macro_resolves_from_inputs) return 0 ;;
        *) return 1 ;;
    esac
}

# A staged package that depends on its generated adapter crate
# (`<pkg>_nros_derived = { path = "../../generated/nros-derived/<pkg>" }`,
# RFC-0071 D13) cannot be LOADED by cargo until that crate exists. `nros
# configure` writes it; a row that skips the sync (no SystemModel may exist for
# it) writes the leaf's settings with `dev image leaf-system --write-settings`,
# which resolves no launch file and writes no model, and the adapter alone with
# `dev image adapter <pkg>:<image>`. Only for a package with a `system.toml`
# beside it that names the adapter, so a case overlay that keeps no adapter
# (`main_macro_misuse_unknown_board`) is left alone.
_cc_write_adapters() {
    local staged="$1" manifest dir cli
    cli="${NROS_CLI_BIN:-$(nros_cli_bin 2>/dev/null || true)}"
    while IFS= read -r -d '' manifest; do
        case "${manifest#"$staged"/}" in
            build/* | */build/* | target/* | */target/*) continue ;;
        esac
        dir="$(dirname "$manifest")"
        [ -f "$dir/system.toml" ] || continue
        local rc=0
        nros_grep_q -E '_nros_derived *=' "$manifest" || rc=$?
        case "$rc" in
            0) ;;
            1) continue ;;
            *) echo "compile-check: could not read $manifest" >&2; return 2 ;;
        esac
        if [ -z "$cli" ]; then
            echo "compile-check: nros CLI not found — cannot write the adapter crate of $dir (just setup-cli)" >&2
            return 2
        fi
        NROS_REPO_DIR="$repo_root" "$cli" dev image leaf-system --write-settings "$dir" >/dev/null || {
            echo "compile-check: could not write the image settings of $dir" >&2
            return 2
        }
        # The leaf is its own bringup; its one image names the adapter's
        # features. The first `[image.<id>]` table is that image.
        local image
        image="$(sed -n 's/^\[image\.\([^].]*\)\]$/\1/p' "$dir/system.toml" | head -n 1)"
        if [ -z "$image" ]; then
            echo "compile-check: $dir/system.toml declares no [image.<id>]" >&2
            return 2
        fi
        NROS_REPO_DIR="$repo_root" "$cli" dev image adapter "$(basename "$dir"):$image" \
            --workspace "$staged" --nano-ros-path "$repo_root" >/dev/null || {
            echo "compile-check: could not write the adapter crate of $dir" >&2
            return 2
        }
    done < <(find "$staged" -maxdepth 4 -name Cargo.toml -print0)
}

# Issue 2777 -- a staged leaf's image settings (`build/<image>/nros-cargo.toml`,
# which `nros configure` writes) are how plain cargo learns what the image
# declares; without them nros-params carves no parameter store and
# `nros::main!` refuses the build. The documented plain-cargo road, so the
# compile is the one a user's `cargo build --config ...` gets. Only when
# exactly one image's settings exist: two would be two different builds.
# Sets `_cc_cfg` to the cargo arguments (empty when none applies).
#
# `$2` (optional) is the manifest the build names. The settings carry the
# `nros build` road's own `[build] target-dir` (`<image>_entry/target`, beside
# the file), so with them a build would move its artifacts there, away from the
# path every row's `output` and every test names. Given a manifest, the
# arguments pin cargo's OWN default instead: the target dir of the workspace
# root that manifest resolves to, exactly where the build went before. A
# builder that sets CARGO_TARGET_DIR passes nothing: the environment already
# outranks a config's `target-dir`.
_cc_image_config() {
    local staged="$1" manifest="${2:-}" _cc_list _cc_found=() _cc_root
    _cc_cfg=()
    if ! _cc_list="$(find "$staged" -path '*/target' -prune -o \
        -path '*/build/*/nros-cargo.toml' -print)"; then
        echo "compile-check: cannot list the image settings under $staged" >&2
        return 1
    fi
    if [ -n "$_cc_list" ]; then
        mapfile -t _cc_found <<<"$_cc_list"
    fi
    if [ "${#_cc_found[@]}" -eq 1 ]; then
        _cc_cfg=(--config "${_cc_found[0]}")
        if [ -n "$manifest" ]; then
            if ! _cc_root="$(cargo locate-project --workspace --message-format plain \
                --manifest-path "$manifest")"; then
                echo "compile-check: cannot find the cargo root of $manifest" >&2
                return 1
            fi
            _cc_cfg+=(--target-dir "$(dirname "$_cc_root")/target")
        fi
    fi
}

stage_tree() {
    # `$4` = `configure` for a row that BUILDS its image (cargo-build,
    # cross-build); see the sync below.
    local id="$1" src="$2" staged="$3" sync_mode="${4:-bindings}"
    _cc_resolver_arg=""
    [ -d "$repo_root/$src" ] || {
        echo "compile-check: source template missing: $src" >&2
        return 2
    }
    rm -rf "$staged"
    mkdir -p "$staged"
    cp -r "$repo_root/$src/." "$staged/"
    # Rewrite the placeholder to the absolute repo root so the staged tree's
    # `path =` deps resolve (mirrors the staging the test used to do inline).
    # NOTE the `|| true`: under `set -euo pipefail`, `find -exec grep +` exits
    # nonzero when NO staged file contains the placeholder (grep's no-match exit
    # propagates through find), which would abort the whole run for any fixture
    # that doesn't use that placeholder. The rewrite is best-effort — a missing
    # placeholder is a no-op, not an error.
    find "$staged" -type f -exec grep -lZ '@NROS_REPO_DIR@' {} + 2>/dev/null \
        | xargs -0 -r sed -i "s#@NROS_REPO_DIR@#$repo_root#g" || true
    apply_case_overlay "$id" "$staged"
    # phase-330 W7.g — templates no longer carry committed SystemModels
    # (W4.a); resolve them into the staged workspace's build dir the same way
    # a user build does. AFTER the overlay, so form/tier rewrites of the
    # INPUTS (main.rs, system.toml) are what gets resolved.
    # Any staged pkg (package.xml) can be a bringup — system.toml is OPTIONAL
    # to the resolver (o4's bringup is launch/ + package.xml only).
    if _cc_row_skips_sync "$id"; then
        _cc_write_adapters "$staged" || return 2
        # An `if`, not `&&`: as the last command of this branch a false `&&`
        # list would become stage_tree's return status and trip errexit.
        if _cc_row_resolves_in_macro "$id"; then
            _cc_resolver_arg="--resolver"
        fi
    elif [ -n "$(find "$staged" -maxdepth 3 -name package.xml -print -quit 2>/dev/null)" ]; then
        local _sync_cli="${NROS_CLI_BIN:-$(nros_cli_bin 2>/dev/null || true)}"
        if [ -z "$_sync_cli" ]; then
            echo "compile-check: nros CLI not found — cannot resolve staged models (just setup-cli)" >&2
            return 2
        fi
        # The sync (C1) alone, `nros dev bindings`: a row compiles its staged
        # crate with `cargo check`, and reads the models, bindings and leaf
        # settings C1 writes and nothing an image's stages 2-4 do. A full
        # `nros configure` also plans every image and, since issue 3087, exits
        # non-zero when one is refused. `n9_workspace`'s `demo_entry` image is,
        # by design (#5322): it has no launch file of its own. The
        # `main_macro_form*` rows never planned it, they only compiled.
        # `nros-cli-core`'s `n9_fixture_image_refused` test pins that shape.
        #
        # A row that BUILDS its image tries the full `nros configure` first:
        # its compile reads `build/<image>/nros-cargo.toml`
        # (`_cc_image_config`), which only the image stages write, and
        # without it nros-params carves no parameter store, so `nros::main!`
        # refuses an image that serves the parameter services (issue 2777;
        # the `orch_sched_tasks_*` rows, #5362/#5363). Some build rows hold
        # an image configure refuses by design (a bringup with no
        # launch file, unbounded string parameters) and compile without settings. So the need is DERIVED
        # rather than listed: a refused configure falls back to C1 alone and
        # says so, and the compile decides. An image that needed the
        # settings still fails its row loudly, naming the command. The
        # configure's refusal is not this row's verdict; the build is (issue
        # 3087).
        if [ "$sync_mode" = configure ]; then
            local _cfg_log="$staged.configure.log"
            if ! ( cd "$staged" && "$_sync_cli" configure ) >"$_cfg_log" 2>&1; then
                echo "compile-check: $id: \`nros configure\` refused an image; staged with C1 alone (\`nros dev bindings\`), the build decides (refusal: $_cfg_log)" >&2
                ( cd "$staged" && "$_sync_cli" dev bindings >/dev/null )
            fi
        else
            ( cd "$staged" && "$_sync_cli" dev bindings >/dev/null )
        fi
        # issue 1454 — this sync is where `nros-launch-resolve` ran, so THIS row
        # is a function of the launch-resolution toolchain and its stamp must
        # say so. Set here rather than guessed at the write site: the condition
        # is "did a bringup get resolved", which only this branch knows.
        _cc_resolver_arg="--resolver"
    fi
}

stage_and_check() {
    local id="$1" src="$2"
    local staged="$out_root/$id"
    echo "== compile-check: $id =="
    stage_tree "$id" "$src" "$staged"
    rm -f "$staged/.compile-ok"
    _cc_stamp_member_versions "$id" "$staged"
    local shared; shared="$(_cc_target_dir "$src" "$staged")"
    NROS_REPO_ROOT="$repo_root" nros_seed_leaf_lock "$staged"
    _cc_image_config "$staged" || return 1
    ( cd "$staged" && CARGO_TARGET_DIR="$shared" cargo check --manifest-path Cargo.toml "${_cc_cfg[@]}" )
    _cc_copy_shared_depinfo "$shared" "$staged"
    nros_write_compile_ok "$staged" "$_cc_resolver_arg"
    echo "   stamped $staged/.compile-ok"
}

# cargo-clippy (issue 1230). Same staging as `cargo-check`, `cargo clippy`
# instead of `cargo check`, same `.compile-ok` stamp.
#
# A separate builder rather than a flag on `cargo-check`, because the two ask
# different questions and a row should say which one it is: `cargo check`
# answers "does this type-check", clippy answers "is it clean under the lints".
# A crate whose lint verdict is the point (`generated_message_crate`: the
# emitted message code under `#![deny(warnings)]` + `#![deny(clippy::all)]`)
# would otherwise have to run its lints through a `post_stage` hook, which is
# where a check goes to be forgotten.
#
# Missing clippy is FATAL here, not a lane skip. It is a rustup component
# (`rustup component add clippy`), the whole `just check` line already requires
# it, and the test this replaces asserted exactly that (issue 1160: a green over
# a lint run that never happened is not a trade worth making).
stage_and_clippy() {
    local id="$1" src="$2"
    local staged="$out_root/$id"
    echo "== compile-clippy: $id =="
    cargo clippy --version >/dev/null 2>&1 || {
        echo "compile-clippy: \`cargo clippy\` is not available — install it with \`rustup component add clippy\` (row $id exists to report a LINT verdict; skipping it would report one nobody measured)" >&2
        exit 2
    }
    stage_tree "$id" "$src" "$staged"
    rm -f "$staged/.compile-ok"
    _cc_stamp_member_versions "$id" "$staged"
    local shared; shared="$(_cc_target_dir "$src" "$staged")"
    NROS_REPO_ROOT="$repo_root" nros_seed_leaf_lock "$staged"
    _cc_image_config "$staged" || return 1
    ( cd "$staged" && CARGO_TARGET_DIR="$shared" cargo clippy --manifest-path Cargo.toml "${_cc_cfg[@]}" )
    _cc_copy_shared_depinfo "$shared" "$staged"
    nros_write_compile_ok "$staged" "$_cc_resolver_arg"
    echo "   stamped $staged/.compile-ok"
}

stage_and_build() {
    local id="$1" src="$2" manifest_dir="${3:-.}" pkg="${4:-demo_entry}"
    local staged="$out_root/$id"
    echo "== build-fixture: $id =="
    stage_tree "$id" "$src" "$staged" configure
    rm -f "$staged/.compile-ok"
    # `manifest_dir` (3rd `id:src:dir` field) builds a member that lives in a
    # subdir excluded from the root workspace (e.g. O.5's `demo_entry/`, O.3's
    # `posix_entry/`). `pkg` (4th field) names the package when it isn't the
    # default `demo_entry` (O.3 builds `posix_entry`).
    NROS_REPO_ROOT="$repo_root" nros_seed_leaf_lock "$staged/$manifest_dir"
    _cc_image_config "$staged" "$staged/$manifest_dir/Cargo.toml" || return 1
    ( cd "$staged" && cargo build -p "$pkg" --manifest-path "$manifest_dir/Cargo.toml" "${_cc_cfg[@]}" )
    nros_write_compile_ok "$staged" "$_cc_resolver_arg"
    # profile-literal-ok: dir vocabulary: echoes the manifest's target-directory name
    echo "   built $staged/$manifest_dir/target/debug/$pkg"
}

# --- VERDICT builders (issue 1620) ------------------------------------------
#
# "No compilation inside tests" had one standing exception: a FAIL-path
# diagnostic, on the grounds that "a build-stage fixture cannot express a
# compile that must fail — a fixture whose configure fails fails the BUILD".
# That conflated two things. What a must-fail test needs from the build stage is
# not an artifact of a SUCCESSFUL compile; it is the compile's VERDICT — its exit
# status and its diagnostics — and a verdict is an artifact like any other.
#
# So these builders run the compile, record what it said, and succeed whatever
# it said. The test asserts the verdict: "it failed, with THIS diagnostic", or,
# for the positive rows, "it succeeded" (plus whatever else the stderr shows).
# The build stage never decides pass/fail for a verdict row — that would put the
# assertion in the wrong place and turn an expected diagnostic into a red build.
#
# Recorded under the row's compile-check dir:
#   .verdict          the STAMP: date, the resolver line (issue 1454) and
#                     `exit=<status>`. Written LAST, so a crashed builder leaves
#                     no stamp and the resolver reports the row as not built.
#   verdict.stdout    / verdict.stderr — the compile's own output, verbatim.
#   verdict.prelude.* — for a row that compiles twice (`*_rebuilds_on_*`), the
#                     FIRST compile's verdict; the files above are the second's.
#
# Infrastructure failures (no source tree, a sync that refuses, cmake absent)
# still fail the BUILD — those are not verdicts about the code under test.

# Write the `.verdict` stamp. $1 staged dir, $2 the recorded compile's exit
# status; `_cc_capture` has already put its stdout/stderr/exit in place.
_cc_write_verdict_stamp() {
    local staged="$1" status="$2" refusal
    # Issue 1926 — the ONE door every verdict builder records through, so the
    # one place to ask whether what it captured IS a verdict. Output carrying
    # the CLI's own self-refusal (stale, or foreign to this checkout) is about
    # the environment, not the row: recording it made the refusal absorbing,
    # because `just setup-cli` moves nothing the row's signature watches.
    # Fail the BUILD instead (an infrastructure failure, like an absent cmake):
    # no `.verdict` is written, the ERR trap marks `.build-failed`, and the
    # next build re-runs the row.
    if refusal="$(_cc_verdict_cli_refusal "$staged")"; then
        echo "compile-check: $(basename "$staged"): the recorded output is the nros CLI refusing to run" >&2
        echo "  (\"$refusal\"), not a verdict about this row — refusing to record it." >&2
        echo "  Rebuild the CLI (just setup-cli) and rebuild the fixtures." >&2
        return 1
    fi
    # Issue 2591 — the same kind of answer from the NETWORK: cargo could not
    # obtain a dependency's source. No input the row's signature watches can
    # change that, so a recorded one stood until a forced rebuild.
    if refusal="$(_cc_verdict_fetch_failure "$staged")"; then
        echo "compile-check: $(basename "$staged"): the recorded output is cargo failing to fetch a" >&2
        echo "  dependency (\"$refusal\"), an answer about the network, not a verdict about this" >&2
        echo "  row — refusing to record it. Rebuild the fixtures once the network is back." >&2
        return 1
    fi
    {
        date -u +%Y-%m-%dT%H:%M:%SZ
        if [ "$_cc_resolver_arg" = "--resolver" ]; then
            printf 'tool:nros-launch-resolve=%s\n' \
                "$(nros_launch_resolver_identity "$repo_root" || echo absent)"
        fi
        printf 'exit=%s\n' "$status"
    } > "$staged/.verdict"
}

# Issue 1926 — print the CLI self-refusal any captured output in <staged>
# carries (the recorded compile's and a prelude's), or return 1.
_cc_verdict_cli_refusal() {
    local staged="$1"
    nros_cli_refusal_in "$staged"/verdict.stdout "$staged"/verdict.stderr \
        "$staged"/verdict.prelude.stdout "$staged"/verdict.prelude.stderr
}

# Issue 2591 — print the source-fetch failure any captured output in <staged>
# carries, or return 1. cargo failing to obtain a dependency is about the
# network at build time, never about the code under test (issue 1926's class).
# ONE list; matched with whitespace collapsed, as `nros_cli_refusal_in` does.
_cc_verdict_fetch_failure() {
    local staged="$1" f flat m
    local markers=(
        "failed to load source for dependency"
        "failed to fetch into"
        "network failure seems to have happened"
        "Couldn't resolve host"
    )
    for f in "$staged"/verdict.stdout "$staged"/verdict.stderr \
        "$staged"/verdict.prelude.stdout "$staged"/verdict.prelude.stderr; do
        [ -f "$f" ] || continue
        flat="$(tr -s ' \t\r\n' '    ' < "$f")"
        for m in "${markers[@]}"; do
            case "$flat" in
                *"$m"*) printf '%s\n' "$m"; return 0 ;;
            esac
        done
    done
    return 1
}

# Run one compile, capturing its verdict under $2 (a file prefix). Never fails on
# the compile's status — returns 0 and records it.
_cc_capture() {
    local staged="$1" prefix="$2"; shift 2
    local rc=0
    ( cd "$staged" && "$@" ) > "$staged/$prefix.stdout" 2> "$staged/$prefix.stderr" || rc=$?
    printf '%s\n' "$rc" > "$staged/$prefix.exit"
    _cc_last_rc="$rc"
}

# Per-row step BEFORE the recorded compile. Only the rebuild-tracking row has
# one: it compiles once (recorded as the prelude), then touches the model the
# sync produced, so the recorded compile is the one that must RE-check.
_cc_verdict_prelude() {
    local id="$1" staged="$2"; shift 2
    case "$id" in
        main_macro_rebuilds_on_model_touch)
            # Where the sync wrote the model is `model_location`'s answer,
            # asked through `nros dev image model-path` — never a spelled layout (issue
            # 1767 item 11). Hermetic like the compile below: an inherited
            # NROS_MODEL_DIR would name someone else's model.
            local model nros_bin
            nros_bin="$(nros_cli_bin)" || return 2
            model="$(env -u NROS_MODEL_DIR -u OUT_DIR "$nros_bin" dev image model-path \
                --bringup-dir "$staged/src/demo_bringup")" || return 2
            [ -f "$model" ] || {
                echo "compile-check: $id: the sync wrote no model at $model" >&2
                return 2
            }
            _cc_capture "$staged" verdict.prelude "$@"
            # Past cargo's mtime resolution, then rewrite the model in place —
            # the same bytes, a new mtime: what `nros configure` does on a re-run.
            sleep 1.1
            cp "$model" "$model.tmp" && mv "$model.tmp" "$model"
            ;;
        *) : ;;
    esac
}

stage_and_check_verdict() {
    local id="$1" src="$2"
    local staged="$out_root/$id"
    echo "== compile-verdict: $id =="
    stage_tree "$id" "$src" "$staged"
    rm -f "$staged/.verdict" "$staged"/verdict.* "$staged/shared-target.d"
    _cc_stamp_member_versions "$id" "$staged"
    local shared; shared="$(_cc_target_dir "$src" "$staged")"
    # Hermetic: an inherited NROS_MODEL_DIR would answer the model question for
    # the macro, which is the very question `main_macro_resolves_from_inputs`
    # asks (issue 0414) — and would point the others at someone else's model.
    NROS_REPO_ROOT="$repo_root" nros_seed_leaf_lock "$staged"
    _cc_image_config "$staged" || return 1
    local cmd=(env -u NROS_MODEL_DIR CARGO_TARGET_DIR="$shared"
        cargo check --color never --manifest-path Cargo.toml "${_cc_cfg[@]}")
    _cc_verdict_prelude "$id" "$staged" "${cmd[@]}"
    _cc_capture "$staged" verdict "${cmd[@]}"
    _cc_copy_shared_depinfo "$shared" "$staged"
    _cc_write_verdict_stamp "$staged" "$_cc_last_rc"
    echo "   recorded $staged/.verdict (exit=$_cc_last_rc)"
}

# cmake configure verdict. A FAILED configure writes neither
# `CMakeFiles/Makefile.cmake` nor a `build.ninja`, so the dep closure
# `compile-check-signature.sh` reads (CMAKE_MAKEFILE_DEPENDS / the RERUN_CMAKE
# edge) does not exist for exactly these rows — and the files they exist to
# test (`cmake/NanoRosNodeRegister.cmake`, the root `CMakeLists.txt`) are outside
# the row's own dir. Without a measured closure an edit to the module under test
# would leave a museum verdict looking fresh (issue 0196). CMake's own trace
# records every listfile it EXECUTED, failure or not, so the closure comes from
# there, as a Make-syntax `verdict.d` the signature's dep-info reader already
# understands.
stage_and_configure_verdict() {
    local id="$1" src="$2"
    local staged="$out_root/$id"
    echo "== configure-verdict: $id =="
    command -v cmake >/dev/null 2>&1 || {
        echo "configure-verdict: cmake absent — row $id records a cmake verdict and cannot be built without it" >&2
        exit 2
    }
    stage_tree "$id" "$src" "$staged"
    rm -f "$staged/.verdict" "$staged"/verdict.*
    rm -rf "$staged/build"
    local cmd=(cmake -S . -B build
        --trace-format=json-v1 --trace-redirect="$staged/verdict.trace.json")
    # A fixture holding per-case bodies (`cases/<id>.cmake`) is told which one.
    [ -d "$staged/cases" ] && cmd+=("-DNROS_VERDICT_CASE=$id")
    _cc_capture "$staged" verdict "${cmd[@]}"
    python3 "$repo_root/scripts/build/cmake-trace-deps.py" \
        "$staged/verdict.trace.json" "$staged/verdict.d"
    rm -f "$staged/verdict.trace.json"
    _cc_write_verdict_stamp "$staged" "$_cc_last_rc"
    echo "   recorded $staged/.verdict (exit=$_cc_last_rc)"
}

# cmake fixtures (id : template-dir relative to repo). Configure + build a C/C++
# template into a PERSISTENT build dir (build/cmake-fixtures/<id>) so the test
# can inspect generated TUs / link sidecars / depfiles AND run/`nm` the produced
# executable — instead of running cmake at test time (issue 0034). The codegen
# step shells the `nros` CLI; cmake or a `codegen entry`-capable `nros` missing
# for a selected row FAILS the build (issue 1758).
cmake_out="$(nros_build_dir "$NROS_KIND_CMAKE_FIXTURES")"

# Issue 0695 split these prereqs into "a recorded skip" (cmake absent) and
# "fatal" (nros / codegen entry — the sweep contract). Issue 1758 finished the
# job: every one is fatal now, but only for an invocation that SELECTED rows
# needing it. A missing tool is never a reason to build less and exit 0; what
# an invocation does not need, its narrowing (ids, builders, lanes) leaves out.

# LANE FILTER — phase-395. Empty (the default) means every lane, which is what
# `build-test-fixtures` wants.
#
# A caller that needs only ONE lane can now say so, and `check-source-gates`
# does: `platform_header_compile` asserts the `platform_hdr_*` snippets, which
# are `cargo-check` records, and nothing else. Building every lane to get them
# dragged in `freertos_firmware` — a `cargo-build` record that needs the
# FreeRTOS KERNEL SUBMODULE, which CI does not provision — and the gate died on
# `missing include ... third-party/freertos/kernel`.
#
# That was a real regression from making the gate build its own fixtures: before
# it built nothing and silently depended on someone else having done so, and
# after it built far more than it needed. Neither is right; asking for the lane
# you assert is.
CC_LANES="${NROS_COMPILE_CHECK_LANES:-}"
# Comma OR space separated. `check-lane-contracts` reads the value as a comma
# list (`[A-Za-z0-9,_-]+`, unquoted), and this matched space-separated only, so
# the one spelling the gate could read selected NO lane here (issue 1656).
CC_LANES="${CC_LANES//,/ }"
_lane_on() {
    [ -z "$CC_LANES" ] && return 0
    case " $CC_LANES " in *" $1 "*) return 0 ;; *) return 1 ;; esac
}

# Issue 1758 — a prerequisite missing for a SELECTED row is a FAILURE. This
# recorded the gap and exited 0, so a lane that needed the rows "built" nothing
# and passed; the consuming test then failed on a missing stamp, far from the
# cause, or — before 0584 — skipped. Called only once a lane has rows to build:
# a lane with nothing selected never asks for its prerequisites at all.
_unmet_lane_prereq() {
    echo "compile-check: FAILED — $1" >&2
    echo "  This invocation selected rows that need it. Provision it, or narrow the" >&2
    echo "  run (NROS_FIXTURE_ID[S] / NROS_FIXTURE_BUILDER / NROS_COMPILE_CHECK_LANES)" >&2
    echo "  so it does not claim them." >&2
    exit 1
}

# The count a lane reports: its number, or SKIPPED(<why>) when the lane never ran.
_lane_count() {
    if [ -n "$2" ]; then printf 'SKIPPED(%s)' "$2"; else printf '%s' "$1"; fi
}

cmake_skipped=""
# Called only when cmake rows are SELECTED (issue 1758), so a caller that asked
# for none never reaches a cmake prerequisite — and one that did fails on it.
cmake_fixture_prereqs() {
    command -v cmake >/dev/null 2>&1 || _unmet_lane_prereq "cmake-fixtures: cmake not on PATH"
    local nb="$(nros_cli_bin 2>/dev/null || true)"
    [ -n "$nb" ] || {
        echo "cmake-fixtures: nros CLI not found — cannot codegen entries (source ./activate.sh, or just setup-cli)" >&2
        exit 2
    }
    "$nb" codegen entry --help >/dev/null 2>&1 || {
        echo "cmake-fixtures: '$nb' lacks 'codegen entry' — stale CLI (just setup-cli)" >&2
        exit 2
    }
    # No `play_launch_parser` check (the store tool is retired, issue 1413;
    # issue 1454 had already MEASURED it unused here: an
    # strace over a cmake-configure build: the resolver runs, this binary never
    # does), and it was the most common reason the whole cmake lane "skipped"
    # (issue 1718: `cpp_robot_entry` never built on live-peer). Issue 1758
    # retired the skip; a check for a tool nothing runs would only turn that
    # into a false failure.
    NROS_CLI_BIN="$nb"
}

build_cmake_fixture() {
    local id="$1" src="$2"
    local bld="$cmake_out/$id"
    [ -d "$repo_root/$src" ] || { echo "cmake-fixtures: template missing: $src" >&2; return 2; }
    echo "== cmake-fixture: $id =="
    rm -rf "$bld"
    mkdir -p "$bld"
    # phase-445 W5 (RFC-0098 D9) — a WORKSPACE template has no root build file,
    # so there is nothing to `cmake -S`. It builds the way its README says and a
    # user does: `nros configure` + `nros build`, in a STAGED copy so neither the
    # generated roots under `build/` nor sync's output touch the source tree.
    # `nros build --all` builds every image the template declares, so a fixture
    # is evidence of each one, a cross image its user builds by name included
    # (GitHub #7208: a FreeRTOS image beside the host default). With no bringup
    # it builds every package (package mode). Its outputs land under
    # `<id>/build/<coord-or-pkg>/cmake/`, which is what the rows' `output` name.
    # The RMW is the image's (`zenoh` in every template), so the old
    # `-DNROS_RMW=zenoh` pin below has nothing to override here.
    if [ ! -f "$repo_root/$src/CMakeLists.txt" ] && [ -f "$repo_root/$src/.colcon_workspace" ]; then
        cp -r "$repo_root/$src/." "$bld/"
        rm -rf "$bld/build" "$bld/generated"
        # Package mode declares no image, and `--all` there is refused.
        local _ws_images=() _ws_rc=0
        ( cd "$repo_root" && nros_git_grep_q '^\[image\.' -- "$src/system.toml" "$src/**/system.toml" ) \
            || _ws_rc=$?
        case "$_ws_rc" in
            0) _ws_images=(--all) ;;
            1) ;;
            *) echo "cmake-fixture: cannot read the images $src declares" >&2
               return 1 ;;
        esac
        bash "$repo_root/scripts/build/warm-offline-cargo.sh"  # root + std deps for an offline build (issue 2560)
        ( cd "$bld" \
            && NROS_REPO_DIR="$repo_root" "$NROS_CLI_BIN" configure >/dev/null \
            && { source "$repo_root/scripts/build/leaf-cache.sh"
                 # The default images' own graphs, every road (west Rust apps
                 # included), through the ONE warm entry; it warms the root too.
                 # With `--all`, every declared image's: the plan a dry run of
                 # the same selection prints.
                 NROS_REPO_DIR="$repo_root" nros_warm_leaf_cache "$bld" "${_ws_images[@]}"; } \
            && NROS_REPO_DIR="$repo_root" "$NROS_CLI_BIN" build --workspace . "${_ws_images[@]}" --offline )
        # issue 1454 — this branch ran `nros configure`, so this fixture is baked
        # from a resolved SystemModel and is a function of the parser that
        # resolved it, exactly like the cargo rows. `require_cmake_fixture`
        # compares the stamp. The OTHER branch below does not sync, and gets no
        # stamp: an assertion about a tool a build never used is the thing this
        # issue is about.
        nros_write_compile_ok "$bld" --resolver
        echo "   built $bld (nros build)"
        return 0
    fi
    # The SDK-Corrosion prefix was derived HERE, inline, and in no other builder
    # — see `scripts/build/cmake-prefix.sh` for what that cost (issue 0493). It
    # is exported once at script scope now; this configure inherits it.
    #
    # Pass both nros cmake vars — different templates name it differently
    # (NROS_CLI_BIN vs NROS_BIN); the unused one is harmless.
    # phase-368 W9 — pin the backend the FIXTURE coordinate means. The template
    # roots now default to cyclonedds for a copied-out USER (no router needed),
    # but a compile-check row's coordinate rmw defaults to zenoh like every
    # manifest row (`row_coord()`), and the E2E tests that consume these
    # artifacts (cpp_multi_node_entry.rs) run them against a zenoh router.
    # Passing it explicitly keeps the fixture at the coordinate the tests
    # expect while the committed template serves users the daemonless default.
    nros_cmake_guard_stale_make "$bld"
    # #5672 — the persistent dir follows the exported compiler launcher.
    nros_cmake_launcher_defs
    cmake -S "$repo_root/$src" -B "$bld" "-DNROS_CLI_BIN=$NROS_CLI_BIN" "-DNROS_BIN=$NROS_CLI_BIN" \
        "-DNROS_RMW=zenoh" "${NROS_CMAKE_LAUNCHER_DEFS[@]}"
    # Issue 0466 — how a cmake fixture gets its parallelism.
    #
    # These templates configure with the DEFAULT generator ("Unix Makefiles"),
    # so `cmake --build` runs a sub-make — and GNU make is the jobserver
    # protocol's native client. Under `nros_pool_run` the unit already carries
    # `MAKEFLAGS=-j<N> --jobserver-auth=fifo:/tmp/GMfifoNNN`, and make 4.4's FIFO
    # style is openable by any descendant (the pipe-FD style is what historically
    # forced projects to unset MAKEFLAGS around cmake). So the sub-make joins the
    # pool and the WHOLE fixture sweep shares one token budget.
    #
    # Passing `-j` here breaks exactly that. Measured under the pool:
    #
    #   cmake --build <dir>        -> silent; joins the jobserver
    #   cmake --build <dir> -j     -> "warning: -j0 forced in submake:
    #                                  resetting jobserver mode"
    #
    # i.e. the bare `-j` (unlimited) evicted the build from the pool and let it
    # run unbounded — the oversubscription the pool exists to prevent, caused by
    # the flag meant to make it fast.
    #
    # Outside a pool there is no budget to join, so ask for a bounded width
    # rather than the unlimited bare `-j`.
    if [ -n "${MAKEFLAGS:-}" ] && case "${MAKEFLAGS:-}" in *jobserver-auth*) true ;; *) false ;; esac; then
        cmake --build "$bld"
    else
        cmake --build "$bld" -j "$(nproc 2>/dev/null || echo 4)"
    fi
    echo "   built $bld"
}

# Cross-target build fixtures (id : src : subdir : pkg : target [: profiles]). Stage
# the template, then `cargo build --target <target> -p <pkg>` from <staged>/<subdir>
# — for firmware Entry-pkg fixtures whose codegen artifact (run_plan.rs) the test
# inspects. Gated on the rust target being installed; absent → no stamp → skip.
# The optional 6th field is a comma-separated profile list (default `debug`): a
# fixture that names `debug,release` stages ONCE and builds both profiles into the
# same tree, so a test can boot the -O0 debug ELF (fast link) OR the -O3 release
# ELF (needed when a -O0 zenoh-pico is too slow to finish a session handshake in
# budget — phase-281 W1 / the connected orch_sched_tasks_freertos test).

stage_and_cross_build() {
    local id="$1" src="$2" subdir="$3" pkg="$4" target="$5" profiles="${6:-debug}"
    local staged="$out_root/$id"
    if ! grep -qx "$target" <<<"$(rustup target list --installed 2>/dev/null)"; then
        echo "cross-build: target $target not installed — skipping $id" >&2
        return 0
    fi
    echo "== cross-build: $id ($pkg @ $target, profiles: $profiles) =="
    stage_tree "$id" "$src" "$staged" configure
    rm -f "$staged/.compile-ok"
    # firmware fixtures read the freertos platform sources + cffi headers from
    # the repo via env (the build.rs codegen + cc compile). Build every requested
    # profile into the one staged tree (debug → target/<t>/debug, release →
    # target/<t>/release).
    #
    # phase-336 note: `profiles` here is a manifest-supplied list of TARGET
    # DIRECTORY names (`debug`, `release`), not cargo profile names — `debug` is
    # the directory `dev` writes to. That is why this maps by hand instead of
    # calling `nros dev profile args`, which speaks profile names.
    NROS_REPO_ROOT="$repo_root" nros_seed_leaf_lock "$staged/$subdir"
    _cc_image_config "$staged" "$staged/$subdir/Cargo.toml" || return 1
    # Issue 1844 — the board facts, from the invoker. A row whose image has no
    # generated `nros-cargo.toml` (`_cc_cfg` empty) has nothing else to carry
    # `FREERTOS_PORT` & co. since
    # phase-484 W2b. REQUIRED: every row here cross-compiles for a board, and
    # a soft skip is what let this lane build only in a shell that still
    # exported an old `activate.sh` port.
    local facts
    facts="$(NROS_CLI="${NROS_CLI_BIN:-$(nros_cli_bin 2>/dev/null || true)}" \
        NROS_REPO_ROOT="$repo_root" nros_board_facts "$staged/$subdir" required)" || return 2
    local profile
    for profile in ${profiles//,/ }; do
        local profile_flag=()
        # profile-literal-ok: dir vocabulary: `profile` here is a manifest target-directory name
        [ "$profile" = "release" ] && profile_flag=(--release)
        echo "   -- profile: $profile"
        # shellcheck disable=SC2086 # one KEY=VALUE word per line
        ( cd "$staged/$subdir" \
            && export $facts \
            && NROS_PLATFORM_FREERTOS_SRC="$repo_root/packages/platform/nros-platform-freertos/src" \
               NROS_PLATFORM_CFFI_INCLUDE="$repo_root/packages/platform/nros-platform-api/include" \
               cargo build "${profile_flag[@]}" --target "$target" -p "$pkg" "${_cc_cfg[@]}" )
    done
    nros_write_compile_ok "$staged" "$_cc_resolver_arg"
    echo "   built $staged/$subdir (target/$target; profiles: $profiles)"
}

# phase-319 W2 (issue 0351) — the fixture INVENTORY lives in
# `examples/fixtures.toml`, not in arrays here. Six hardcoded colon-delimited
# arrays used to sit at this spot; `check-fixtures-stale.sh` enumerates the
# manifest, so it could not see any of them (issue 0350 hid there for three
# days), and AGENTS.md:79 already said they belong in the manifest.
#
# The per-builder functions below are unchanged — only where the list comes from
# moved. Record fields (\x1f-separated):
#   id, builder, dir, pkg, manifest_dir, target, profiles, output
#
# `NROS_FIXTURE_ID=<id>` narrows to one row, matching workspace-fixtures-build.sh.
id_filter="${NROS_FIXTURE_ID:-}"

# `NROS_FIXTURE_BUILDER=<builder>[,<builder>…]` narrows to whole BUILDERS
# (issue 0871). The id filter selects one row; this selects one kind of row, and
# the difference matters for a caller that can only satisfy some prerequisites.
#
# CI's `check` job is the case that needed it: `check-source-gates` asserts the
# `cxx-syntax` stamps, which need a C++ compiler and nothing else, while the
# `cargo-check` and `cmake-configure` rows in the same manifest need
# `nros-launch-resolve` from `activate.sh`. Building
# everything there fails on prerequisites the job does not have and never
# reaches the rows it actually needs.
#
# An unknown name is an ERROR, not an empty sweep — the issue-0406 rule the id
# filter already follows one line down: a narrowing that selects nothing must
# say so rather than "succeed".
builder_filter="${NROS_FIXTURE_BUILDER:-}"
# The ONE spelling of this script's builder set — the id guard, the pool fan-out
# and this validation all iterate it (they were three literal copies).
_cc_all_builders="cargo-check cargo-clippy cargo-check-verdict cargo-build cross-build cmake-configure cmake-configure-verdict cxx-syntax cxx-syntax-verdict cxx-compile-verdict fixture-script"
if [ -n "$builder_filter" ]; then
    for _cc_want in ${builder_filter//,/ }; do
        case " $_cc_all_builders " in
            *" $_cc_want "*) ;;
            *) echo "NROS_FIXTURE_BUILDER: unknown builder '$_cc_want' (known: $_cc_all_builders)" >&2
               exit 2 ;;
        esac
    done
fi

# The PX4 compile checks are not manifest rows (their leaves generate
# `px4_msgs` from the PX4-Autopilot submodule), but they are selectable the same
# way: by id, one pool unit each. Before issue 1758 this section ran inside
# EVERY unit regardless of its id — 87 redundant px4 codegens per sweep — and
# skipped with exit 0 when the submodule was absent, so a lane that needed
# `px4_bridge_ffi` built nothing and said so only on stderr.
# GitHub #6914 -- the ids live in one file, which the build-source preflight
# reads too.
# shellcheck source=scripts/build/px4-compile-checks.sh
source "$repo_root/scripts/build/px4-compile-checks.sh"
_cc_px4_ids="$NROS_PX4_COMPILE_CHECK_IDS"
_cc_is_px4_id() { nros_px4_compile_check_id "$1"; }
# Selected when the px4 lane is on, no builder narrowing excludes it (px4 is
# not a manifest builder, so any NROS_FIXTURE_BUILDER narrowing leaves it out),
# and the id narrowing names it — or there is none.
_cc_px4_selected() {
    _lane_on px4 || return 1
    [ -z "$builder_filter" ] || return 1
    [ -z "$id_filter" ] || _cc_is_px4_id "$id_filter"
}

# Is this builder in the current narrowing? No filter = every builder.
_cc_builder_enabled() {
    [ -z "$builder_filter" ] && return 0
    case ",$builder_filter," in *",$1,"*) return 0 ;; esac
    return 1
}

compile_check_records() {
    # A disabled builder yields NO rows, so every per-builder loop below is
    # narrowed by this one gate rather than by five copies of the same
    # condition. The counts at the end then report 0 for it, which is honest:
    # nothing was asked for and nothing was built.
    _cc_builder_enabled "$1" || return 0
    # Issue 2510 — the lane's coordinates narrow the rows exactly as they
    # narrow every other fixture family: a row stating a `platform` the lane
    # does not hold is not built (and its tests skip by the same field). A
    # named id is built whatever the lane, because whoever named it asked.
    local -a scope=()
    if [ -z "$id_filter" ] && [ -n "${NROS_FIXTURE_COORDS:-}" ]; then
        scope=(--coords-from "$NROS_FIXTURE_COORDS")
    fi
    python3 "$repo_root/scripts/build/fixtures-manifest.py" list-compile-checks \
        --builder "$1" ${id_filter:+--id "$id_filter"} "${scope[@]}"
}

# Issue 0406 — a narrowing that selects no compile-check row used to run every
# per-builder loop over an empty list and finish "successfully". Decide once,
# up front, whether that emptiness is a benign cross-builder sweep miss or a
# broken invocation; the guard owns the distinction.
if [ -n "$id_filter" ]; then
    _cc_matched=0
    _cc_is_px4_id "$id_filter" && _cc_matched=1
    for _cc_builder in $_cc_all_builders; do
        # Deliberately NOT `compile_check_records` — that honours the builder
        # narrowing, and "this id is in a builder you did not ask for" is not
        # the same fact as "this id does not exist" (issue 0406's distinction).
        _cc_matched=$((_cc_matched + $(python3 "$repo_root/scripts/build/fixtures-manifest.py" \
            list-compile-checks --builder "$_cc_builder" --id "$id_filter" | wc -l)))
    done
    # issue 1536 — a `west-*` compile-check row is built by the Zephyr lane
    # (`west-fixtures.sh`), never here. Say so and name the narrowing that
    # builds it, instead of the guard's "not a compile_check_fixture for
    # platform= lang=" — true of no coordinate, and no help.
    if [ "$_cc_matched" -eq 0 ]; then
        for _cc_builder in west-build west-configure; do
            if [ -n "$(python3 "$repo_root/scripts/build/fixtures-manifest.py" \
                list-compile-checks --builder "$_cc_builder" --id "$id_filter")" ]; then
                echo "fixtures: NROS_FIXTURE_ID='${id_filter}' is a ${_cc_builder} compile check, built by the Zephyr west lane, not here. Build it alone with:"
                echo "            NROS_ZEPHYR_FIXTURE_FILTER=${id_filter} bash scripts/build/west-fixtures.sh"
                exit 0
            fi
        done
    fi
    if [ "$_cc_matched" -eq 0 ]; then
        # shellcheck source=scripts/build/fixture-id-guard.sh
        source "$repo_root/scripts/build/fixture-id-guard.sh"
        nros_fixture_id_no_match "$id_filter" env compile_check_fixture "" ""
        exit 0
    fi
    unset _cc_matched _cc_builder
fi

# phase-336 W7 — fan the rows out under the jobserver when this invocation is
# NOT already narrowed to one.
#
# Every row stages its own tree under `$out_root/$id` and builds it, so the rows
# are independent; walking them serially left a 32-core host ~95 % idle
# (measured: 5 of 27 rows in 10 minutes, ONE rustc running). Each unit re-invokes
# this script with `NROS_FIXTURE_ID=<id>`, which is the narrowing the manifest
# reader already supports — so the per-row code path below is unchanged and is
# still exactly what runs.
#
# The pool falls back to a serial walk when an outer jobserver already owns the
# tokens (NROS_JOBSERVER=1) or pinned make 4.4 is absent.
# issue 1656 — `NROS_FIXTURE_IDS=<id>[,<id>…]` narrows the fan-out to an id SET.
# The id filter above selects one row; a lane that must build exactly the stamps
# its tests read (`test-lane-contracts`, the lane census) needs several, DERIVED
# by `scripts/test/lane-compile-stamps.py`, never authored. Every named id must
# be a row this script builds — an unknown one is an error (issue 0406's rule),
# and an EMPTY set builds nothing and says so rather than widening to every row.
ids_filter=""
if [ -n "${NROS_FIXTURE_IDS+set}" ]; then
    [ -z "$id_filter" ] || {
        echo "compile-check: NROS_FIXTURE_ID and NROS_FIXTURE_IDS are exclusive" >&2
        exit 2
    }
    ids_filter="${NROS_FIXTURE_IDS//,/ }"
    if [ -z "${ids_filter// /}" ]; then
        echo "compile-check: NROS_FIXTURE_IDS is empty — nothing to build."
        exit 0
    fi
    _cc_known=" $_cc_px4_ids "
    for _cc_builder in $_cc_all_builders; do
        while IFS=$'\x1f' read -r _id _rest; do
            [ -n "$_id" ] && _cc_known="$_cc_known$_id "
        done < <(python3 "$repo_root/scripts/build/fixtures-manifest.py" \
                     list-compile-checks --builder "$_cc_builder")
        wait $! || { echo "compile-check-fixtures.sh: \`fixtures-manifest.py list-compile-checks\` failed (issue 2424)" >&2; exit 1; }
    done
    for _id in $ids_filter; do
        case "$_cc_known" in
            *" $_id "*) ;;
            *) echo "compile-check: NROS_FIXTURE_IDS names '$_id', which is not a row this script builds" >&2
               exit 2 ;;
        esac
    done
    unset _cc_known _cc_builder _id _rest
fi

if [ -z "$id_filter" ] && { [ "${NROS_COMPILE_CHECK_POOL:-1}" = "1" ] || [ -n "$ids_filter" ]; }; then
    # Issue 2510 — say which rows this stage is building and which the lane
    # leaves out, so a scope that never arrived is visible in the log instead
    # of surfacing as a row failing on a platform the lane does not provision.
    if [ -n "${NROS_FIXTURE_COORDS:-}" ]; then
        _cc_all="$(python3 "$repo_root/scripts/build/fixtures-manifest.py" list-compile-checks | cut -d$'\x1f' -f1 | sort)"
        _cc_in="$(python3 "$repo_root/scripts/build/fixtures-manifest.py" list-compile-checks --coords-from "$NROS_FIXTURE_COORDS" | cut -d$'\x1f' -f1 | sort)"
        _cc_out="$(comm -23 <(printf '%s\n' "$_cc_all") <(printf '%s\n' "$_cc_in") | tr '\n' ' ')"
        echo "compile-check: scoped to the lane's coordinates ($NROS_FIXTURE_COORDS); out of lane: ${_cc_out:-none}"
        unset _cc_all _cc_in _cc_out
    else
        echo "compile-check: every row (no lane coordinates set)"
    fi
    _cc_ids=""
    for _cc_builder in $_cc_all_builders; do
        while IFS=$'\x1f' read -r _id _rest; do
            [ -n "$_id" ] || continue
            case " $_cc_ids " in *" $_id "*) continue ;; esac
            if [ -n "$ids_filter" ]; then
                case " $ids_filter " in *" $_id "*) ;; *) continue ;; esac
            fi
            _cc_ids="$_cc_ids $_id"
        done < <(compile_check_records "$_cc_builder")
    done
    unset _cc_builder _id _rest
    if _lane_on px4 && [ -z "$builder_filter" ]; then
        for _id in $_cc_px4_ids; do
            if [ -n "$ids_filter" ]; then
                case " $ids_filter " in *" $_id "*) ;; *) continue ;; esac
            fi
            _cc_ids="$_cc_ids $_id"
        done
    fi
    if [ -n "$_cc_ids" ]; then
        # shellcheck source=scripts/build/jobserver-pool.sh
        source "$repo_root/scripts/build/jobserver-pool.sh"
        _cc_rc=0
        # Issue 2510 — a unit that fails says WHICH row it was, in place and
        # in the stage's own summary. A unit can die under errexit before it
        # prints its one-row summary, and the units' output interleaves, so
        # without this the only evidence of a failed row was its build
        # error somewhere among thousands of lines.
        _cc_fail_dir="$(mktemp -d "${TMPDIR:-/tmp}/compile-check-failed.XXXXXX")"
        # `env -u NROS_FIXTURE_IDS`: a unit is ONE row, and the set filter it
        # would otherwise inherit is exclusive with the id filter it is given.
        _cc_units() {
            for _id in $_cc_ids; do
                printf 'env -u NROS_FIXTURE_IDS NROS_FIXTURE_ID=%s NROS_COMPILE_CHECK_POOL=0 bash %s/scripts/build/compile-check-fixtures.sh || { echo "compile-check: row %s FAILED" >&2; : > %s/%s; exit 1; }\n' \
                    "$_id" "$repo_root" "$_id" "$_cc_fail_dir" "$_id"
            done
        }
        if [ "${NROS_COMPILE_CHECK_POOL:-1}" = "1" ]; then
            nros_pool_run compile-check < <(_cc_units) || _cc_rc=$?
        else
            # Pool disabled but an id SET asked for: the same units, serially,
            # KEEPING GOING past a failed unit (the pool's own serial fallback
            # does the same) — the lane census stages this way, so one broken
            # row costs that row's targets their admission and nothing else.
            while IFS= read -r _cc_unit; do
                bash -c "$_cc_unit" || _cc_rc=1
            done < <(_cc_units)
        fi
        # Each unit prints its OWN one-row summary, so the parent must print the
        # aggregate itself — otherwise the last unit's counts (check=1 …) read
        # as the whole stage's.
        _cc_failed="$(cd "$_cc_fail_dir" && ls -1 | sort | tr '\n' ' ')"
        rm -rf "$_cc_fail_dir"
        if [ "$_cc_rc" = "0" ]; then
            echo "compile-check fixtures built: $(printf '%s\n' $_cc_ids | wc -l) row(s) across $(printf '%s\n' $_cc_all_builders | wc -l) builders."
        elif [ -n "$_cc_failed" ]; then
            echo "compile-check: FAILED — $(printf '%s\n' $_cc_failed | wc -l) row(s) did not build: ${_cc_failed% }" >&2
            echo "  Each row's output ends at its error; search the log for 'row <id> FAILED'." >&2
            echo "  Rebuild one alone: NROS_FIXTURE_ID=<id> bash scripts/build/compile-check-fixtures.sh" >&2
        else
            echo "compile-check: FAILED (exit $_cc_rc) with no row reporting a failure — the pool itself failed; read its output above." >&2
        fi
        exit $_cc_rc
    fi
    if [ -n "$ids_filter" ]; then
        # Every named id was filtered out by the builder narrowing — say so;
        # falling through would build EVERY row, the opposite of what was asked.
        echo "compile-check: NROS_FIXTURE_IDS selected no row under NROS_FIXTURE_BUILDER='${builder_filter}' — nothing built."
        exit 0
    fi
    unset _cc_ids
fi


# phase-319 W3 (issue 0351) — record the build INPUTS after a successful build.
#
# `.compile-ok` says only THAT a build succeeded, never what from, so a source
# edit left it valid-looking forever. `.inputsig` is the workspace lane's answer
# (`workspace-fixture-signature.sh`): written only on success, recomputed and
# compared by the staleness probe. A failed build leaves the OLD signature
# untouched — but its `.compile-ok`/artifact was already removed by the builder,
# so "failed" and "stale" both surface, never "fresh".
# phase-319 W3 (issue 0351) — mark a fixture whose build FAILED, so the test-side
# resolver can tell "broken" from "toolchain absent". Both used to present as a
# missing artifact, and the light tier skipped on both — which is how issue 0350
# stayed green while this whole lane was red.
#
# Cleared at the start of every attempt (same discipline as `.compile-ok`), so a
# marker only ever describes the most recent run.
clear_build_failed() {
    rm -f "$1/.build-failed" 2>/dev/null || true
}

mark_build_failed() {
    local stamp_dir="$1" id="$2" builder="$3"
    mkdir -p "$stamp_dir"
    printf 'fixture %s (builder %s) failed to build at %s\n' \
        "$id" "$builder" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" > "$stamp_dir/.build-failed"
}

# Run one builder, marking + re-raising on failure. `set -e` still aborts the
# script afterwards (fail-fast is deliberate); the marker is what survives for
# the resolver.
#
# The builder runs in a SUBSHELL with its own `set -e`, NOT as `if ! builder`.
# Bash suppresses errexit for the entire body of a function invoked in a
# condition context, so `if ! build_cmake_fixture …` let a failing `cmake -S`
# fall through to the next line and the function returned its trailing `echo`'s
# status — a broken fixture reported as built. Caught by this phase's own
# acceptance test; the subshell keeps errexit live where the work happens and
# still lets us handle the status.
# Marking uses an ERR TRAP, not a status check, because bash disables errexit for
# anything in a condition context — `if ! builder`, `builder || rc=$?`, AND a
# `( set -e; builder )` subshell inside such a list all let a failing `cmake -S`
# fall through to the next line, so the function returned its trailing `echo`'s
# status and a broken fixture reported as BUILT. Both wrong shapes were caught by
# this phase's own acceptance test before landing.
#
# With the trap there is no condition context: the builder is called bare, so
# errexit still aborts the script (fail-fast is deliberate) and the trap records
# WHICH fixture died on the way out. Needs `set -E` so functions inherit it.
CURRENT_FIXTURE_STAMP_DIR=""
CURRENT_FIXTURE_ID=""
CURRENT_FIXTURE_BUILDER=""

on_fixture_err() {
    [ -n "$CURRENT_FIXTURE_STAMP_DIR" ] || return 0
    mark_build_failed "$CURRENT_FIXTURE_STAMP_DIR" "$CURRENT_FIXTURE_ID" "$CURRENT_FIXTURE_BUILDER"
}
trap on_fixture_err ERR

run_fixture() {
    local stamp_dir="$1" id="$2" builder="$3"; shift 3
    clear_build_failed "$stamp_dir"
    CURRENT_FIXTURE_STAMP_DIR="$stamp_dir"
    CURRENT_FIXTURE_ID="$id"
    CURRENT_FIXTURE_BUILDER="$builder"
    "$@"
    CURRENT_FIXTURE_STAMP_DIR=""
}

write_compile_check_sig() {
    local record="$1" stamp_dir="$2"
    mkdir -p "$stamp_dir"
    bash "$repo_root/scripts/build/compile-check-signature.sh" "$record" \
        > "$stamp_dir/.inputsig" 2>/dev/null || rm -f "$stamp_dir/.inputsig"
}

# phase-489 W6 — REUSE a row whose inputs did not change, like the west lane
# already does (issue 0509, `west-fixtures.sh`). Every builder below used to
# `rm -rf` its staged dir and rebuild unconditionally, so a no-change re-run of
# `just build linux` spent ~41 of its ~79 minutes (4-core box) re-making
# fixtures byte-for-byte: the warm tree a self-hosted lane keeps bought nothing
# here.
#
# The freshness question was already answered and thrown away: the `.inputsig`
# written after each build is the SAME signature the test-side staleness probe
# recomputes (issue 0196's rule — the build may not watch less than the gate),
# covering the manifest record, the row's sources, the dep closure its last
# build recorded (`*.d`), the CLI's codegen fingerprint and the launch
# resolver's identity. Reuse requires ALL of: an identical signature, no
# `.build-failed`, the success marker the builder writes (`.compile-ok`, or a
# recorded `.verdict` for verdict rows) and the declared `output`. Any doubt
# falls through to the old unconditional rebuild, so the failure mode is the
# old cost, never a stale fixture. `NROS_COMPILE_CHECK_REBUILD=1` forces it.
cc_row_reusable() {
    local record="$1" stamp_dir="$2" want have _id _b _d _p mdir _t _pr output
    [ "${NROS_COMPILE_CHECK_REBUILD:-0}" = 0 ] || return 1
    # The record's own fields; `output` is cut at the next separator because
    # `read`'s last variable keeps the rest of the record.
    IFS=$'\x1f' read -r _id _b _d _p mdir _t _pr output <<< "$record"
    output="${output%%$'\x1f'*}"
    [ -f "$stamp_dir/.inputsig" ] && [ ! -e "$stamp_dir/.build-failed" ] || return 1
    case "$output" in
        ""|.compile-ok)
            # The marker IS the artifact (or a verdict row's recorded verdict).
            [ -f "$stamp_dir/.compile-ok" ] || [ -f "$stamp_dir/.verdict" ] || return 1 ;;
        *)
            # A built artifact: under the staged dir, or under its manifest dir
            # (`stage_and_build` builds `<staged>/<mdir>`). Missing → rebuild:
            # a missing artifact must build, never be skipped.
            [ -e "$stamp_dir/$output" ] || [ -e "$stamp_dir/${mdir:-.}/$output" ] || return 1 ;;
    esac
    # Issue 1926 — a verdict recorded before `_cc_write_verdict_stamp` refused
    # CLI self-refusals may still be on disk, and its signature still matches:
    # never reuse one. Asked of every row that holds a `.verdict`, whatever its
    # declared `output` (the verdict rows declare `.verdict` itself).
    if [ -f "$stamp_dir/.verdict" ] && _cc_verdict_cli_refusal "$stamp_dir" >/dev/null; then
        echo "   not reusing $stamp_dir — its recorded verdict is the nros CLI refusing to run (issue 1926)"
        return 1
    fi
    # Issue 2591 — nor one that records cargo failing to fetch a dependency.
    if [ -f "$stamp_dir/.verdict" ] && _cc_verdict_fetch_failure "$stamp_dir" >/dev/null; then
        echo "   not reusing $stamp_dir — its recorded verdict is a dependency fetch failure (issue 2591)"
        return 1
    fi
    want="$(bash "$repo_root/scripts/build/compile-check-signature.sh" "$record" 2>/dev/null || true)"
    have="$(cat "$stamp_dir/.inputsig" 2>/dev/null || true)"
    [ -n "$want" ] && [ "$want" = "$have" ] || return 1
    echo "   reused $stamp_dir — inputs unchanged (.inputsig)"
}

# cargo-check. A row with a TARGET is an in-place cross-check of an existing
# example dir; without one it is a staged `cargo check` whose stamp is the proof.
while IFS=$'\x1f' read -r id builder dir pkg mdir target profiles output; do
    [ -n "$id" ] || continue
    [ -n "$target" ] && continue
    _cc_rec="$id$(printf '\x1f')$builder$(printf '\x1f')$dir$(printf '\x1f')$pkg$(printf '\x1f')$mdir$(printf '\x1f')$target$(printf '\x1f')$profiles$(printf '\x1f')$output"
    if ! cc_row_reusable "$_cc_rec" "$out_root/$id"; then
        run_fixture "$out_root/$id" "$id" "$builder" stage_and_check "$id" "$dir"
        write_compile_check_sig "$_cc_rec" "$out_root/$id"
    fi
done < <(_lane_on cargo-check && compile_check_records cargo-check || true)

# cargo-clippy. No target-bearing variant: a cross clippy would need the target
# toolchain, and no row asks for one.
while IFS=$'\x1f' read -r id builder dir pkg mdir target profiles output; do
    [ -n "$id" ] || continue
    _cc_rec="$id$(printf '\x1f')$builder$(printf '\x1f')$dir$(printf '\x1f')$pkg$(printf '\x1f')$mdir$(printf '\x1f')$target$(printf '\x1f')$profiles$(printf '\x1f')$output"
    if ! cc_row_reusable "$_cc_rec" "$out_root/$id"; then
        run_fixture "$out_root/$id" "$id" "$builder" stage_and_clippy "$id" "$dir"
        write_compile_check_sig "$_cc_rec" "$out_root/$id"
    fi
done < <(_lane_on cargo-clippy && compile_check_records cargo-clippy || true)

# cargo-check-verdict (issue 1620) — record the compile's verdict, never fail on it.
while IFS=$'\x1f' read -r id builder dir pkg mdir target profiles output; do
    [ -n "$id" ] || continue
    _cc_rec="$id$(printf '\x1f')$builder$(printf '\x1f')$dir$(printf '\x1f')$pkg$(printf '\x1f')$mdir$(printf '\x1f')$target$(printf '\x1f')$profiles$(printf '\x1f')$output"
    if ! cc_row_reusable "$_cc_rec" "$out_root/$id"; then
        run_fixture "$out_root/$id" "$id" "$builder" stage_and_check_verdict "$id" "$dir"
        write_compile_check_sig "$_cc_rec" "$out_root/$id"
    fi
done < <(_lane_on cargo-check-verdict && compile_check_records cargo-check-verdict || true)

# cmake-configure-verdict (issue 1620). Stamps under compile-check/<id>, NOT
# cmake-fixtures/<id>: it shares the verdict contract with the cargo rows above,
# and the signature/stale probe key their dir on `builder = cmake-configure`.
while IFS=$'\x1f' read -r id builder dir pkg mdir target profiles output; do
    [ -n "$id" ] || continue
    _cc_rec="$id$(printf '\x1f')$builder$(printf '\x1f')$dir$(printf '\x1f')$pkg$(printf '\x1f')$mdir$(printf '\x1f')$target$(printf '\x1f')$profiles$(printf '\x1f')$output"
    if ! cc_row_reusable "$_cc_rec" "$out_root/$id"; then
        run_fixture "$out_root/$id" "$id" "$builder" stage_and_configure_verdict "$id" "$dir"
        write_compile_check_sig "$_cc_rec" "$out_root/$id"
    fi
done < <(_lane_on cmake-configure-verdict && compile_check_records cmake-configure-verdict || true)

while IFS=$'\x1f' read -r id builder dir pkg mdir target profiles output; do
    [ -n "$id" ] || continue
    _cc_rec="$id$(printf '\x1f')$builder$(printf '\x1f')$dir$(printf '\x1f')$pkg$(printf '\x1f')$mdir$(printf '\x1f')$target$(printf '\x1f')$profiles$(printf '\x1f')$output"
    if ! cc_row_reusable "$_cc_rec" "$out_root/$id"; then
        run_fixture "$out_root/$id" "$id" "$builder" \
            stage_and_build "$id" "$dir" "${mdir:-.}" "${pkg:-demo_entry}"
        write_compile_check_sig "$_cc_rec" "$out_root/$id"
    fi
done < <(_lane_on cargo-build && compile_check_records cargo-build || true)

while IFS=$'\x1f' read -r id builder dir pkg mdir target profiles output; do
    [ -n "$id" ] || continue
    _cc_rec="$id$(printf '\x1f')$builder$(printf '\x1f')$dir$(printf '\x1f')$pkg$(printf '\x1f')$mdir$(printf '\x1f')$target$(printf '\x1f')$profiles$(printf '\x1f')$output"
    if ! cc_row_reusable "$_cc_rec" "$out_root/$id"; then
        run_fixture "$out_root/$id" "$id" "$builder" \
            stage_and_cross_build "$id" "$dir" "${mdir:-.}" "$pkg" "$target" "${profiles:-debug}"
        write_compile_check_sig "$_cc_rec" "$out_root/$id"
    fi
done < <(_lane_on cross-build && compile_check_records cross-build || true)
# C++ syntax-only compile-checks (id : snippet.cpp under
# packages/testing/nros-tests/fixtures/cpp_compat_snippets/). `c++ -fsyntax-only`
# the snippet against the nros-cpp / nros-c / compat include set — a compile-only
# proof the public C++ API headers type-check. Stamped into build/compile-check
# (same resolver as the cargo compile-checks).
snippet_dir="$repo_root/packages/testing/nros-tests/fixtures/cpp_compat_snippets"

# `cxx_syntax_check <id> [verdict]`. With `verdict` it is the `cxx-syntax-verdict`
# builder (issue 1656): the SAME compile over the same include set, but its exit
# status and diagnostics are RECORDED (`.verdict`, `verdict.stderr`) and the
# build succeeds whatever the compiler said — the shape issue 1620 gave cargo and
# cmake, for a snippet that MUST FAIL (`platform_hdr_baremetal_heap_no_malloc`).
#
# A `.c` snippet (phase-492 W7/W8, the `c_rosidl_*` refusals) is compiled as
# C11 by `${CC:-cc}` over the same include set plus the committed rosidl-laid-out
# codegen goldens, so it can `#include <std_msgs/msg/string.h>` as a ported file
# does. One snippet per id: a `.c` beside a `.cpp` of the same id is refused.
cxx_syntax_check() {
    local id="$1" mode="${2:-stamp}"
    local src="$snippet_dir/$id.cpp"
    local staged="$out_root/$id"
    local lang=cxx
    if [ -f "$snippet_dir/$id.c" ]; then
        [ -f "$src" ] && { echo "cxx-syntax: $id has BOTH a .c and a .cpp snippet" >&2; return 2; }
        src="$snippet_dir/$id.c"
        lang=c
    fi
    [ -f "$src" ] || { echo "cxx-syntax: snippet missing: $src" >&2; return 2; }
    echo "== cxx-syntax${mode/#stamp/}: $id =="
    mkdir -p "$staged"
    rm -f "$staged/.compile-ok" "$staged/.verdict" "$staged"/verdict.*
    local cxx="${CXX:-c++}"
    # Issue 0034 — the per-build generated config headers MUST precede the
    # source include dir: `packages/api/nros-cpp/include/rclcpp/detail/nros_cpp_config_generated.h`
    # is a stub that `#error`s, so if it is searched first the real header
    # (placed into $cc_placed by the generation build below, issue 1824) is
    # never reached. Prepend the generated dirs.
    # Where they are is `nros locate artifact` (phase-484 W6b), never a spelled
    # path.
    local inc=() hdr
    for hdr in cpp-config-header c-config-header; do
        hdr="$(nros_locate_artifact "$hdr" --placed-dir "$cc_placed")" || hdr=""
        # `<root>/nros-<lang>-generated/<subdir>/<file>.h` -> the `-generated` dir.
        # The subdir differs per language (`rclc/detail` for C, `nros` for C++).
        [ -n "$hdr" ] && [ -f "$hdr" ] && inc+=(-I "${hdr%-generated/*}-generated")
    done
    # phase-329 W5 — the platform-header snippets `#include <nros/platform.h>`,
    # which lives ONLY in nros-platform-api (the RFC-0042 D1 canonical header).
    # Prepend it so it resolves; unique location, so no shadowing risk.
    inc+=(-I "$repo_root/packages/platform/nros-platform-api/include"
          -I "$repo_root/packages/api/nros-cpp/include"
          -I "$repo_root/packages/api/nros-c/include")
    # Best-effort: a snippet that doesn't compile (pre-existing API drift or a
    # missing generated header) does NOT fail build-test-fixtures — it just
    # leaves no `.compile-ok`, so the consuming test reports the gap per tier
    # (hard-fail full / [SKIPPED] light). The compile error is in this log.
    #
    # issue 1032 — that sentence was an ASSERTION ABOUT ANOTHER FILE, and it was
    # false for three snippets. `cpp_api_drift.rs` caught the error and skipped
    # unconditionally, and `spin_until_future_complete` had no consumer at all,
    # so "does not fail here because it fails there" failed NOWHERE. Deferring a
    # report is only safe while something is on the other end; if you add a
    # snippet, add its assertion in the same commit.
    # phase-363 W4 — `-MD -MF` so the compiler records which headers it actually
    # read. Without it these rows had NO measured closure: their signature was
    # the snippet plus two hand-named include TREES, so a header reached through
    # a third path (nros-platform-api, or a generated
    # config header under `target/`) was invisible. `-MD` composes with
    # `-fsyntax-only` — no object is produced, the dep list still is.
    # phase-438 W2 — the std surface is REQUESTED now, never discovered from the
    # include path, so a snippet that ports rclcpp code has to ask.
    #
    # A RULE, not a list, because a list drifts: `platform_hdr_*` snippets exist
    # to prove `<nros/platform.h>` type-checks on a FREESTANDING target, and
    # handing them the std surface would weaken exactly what they measure. Every
    # other snippet here reaches `<rclcpp/rclcpp.hpp>` — the ported flavour —
    # and gets the flag, matching what `cmake/NanoRosAmentSurface.cmake` sets
    # for a real consumer.
    #
    # Measured need: `rclcpp_node_options` (rclcpp::NodeOptions) and
    # `spin_until_future_complete` (rclcpp::Node) fail without it;
    # `subscription_with_info` does not. All three are on the same side of the
    # rule, which is the point of having one.
    local std_opt=()
    case "$id" in
        platform_hdr_*) ;;
        *) std_opt=(-DNROS_CPP_STD=1) ;;
    esac
    local lang_std=-std=c++14
    if [ "$lang" = c ]; then
        cxx="${CC:-cc}"
        lang_std=-std=c11
        std_opt=()
        inc+=(-I "$repo_root/packages/cli/rosidl-codegen/tests/fixtures/fingerprint-corpus/expected/rosidl")
    fi
    rm -f "$staged/deps.d"
    if [ "$mode" = verdict ]; then
        _cc_resolver_arg=""
        _cc_capture "$staged" verdict "$cxx" "$lang_std" -fsyntax-only \
            "${std_opt[@]+"${std_opt[@]}"}" -MD -MF "$staged/deps.d" "${inc[@]}" "$src"
        _cc_write_verdict_stamp "$staged" "$_cc_last_rc"
        echo "   recorded $staged/.verdict (exit=$_cc_last_rc)"
        return 0
    fi
    if "$cxx" "$lang_std" -fsyntax-only "${std_opt[@]+"${std_opt[@]}"}" -MD -MF "$staged/deps.d" "${inc[@]}" "$src"; then
        nros_write_compile_ok "$staged"
        echo "   stamped $staged/.compile-ok"
    else
        echo "   cxx-syntax FAILED for $id (no stamp; consuming test will report)" >&2
    fi
}

# cxx-compile-verdict (issue 1656) — ONE compile of a fixture dir's source with
# an argument list the row states as a FILE (`<dir>/cases/<id>.args`, one
# argument per line, `#` comments), by the compiler for the row's `target`
# (`<target>-g++`, newest SDK-store install first, then PATH; no target: the
# host `${CXX:-c++}`). Recorded like every verdict row, plus `verdict.tool`:
# the compiler path, or `absent`. A missing CROSS compiler is a recorded
# verdict, not a build failure — the consuming test decides whether that is a
# skip, as `cross_libc_precedence_gate.rs` did when it ran the compiler itself.
#
# An argument naming a file or directory under the fixture dir is made
# ABSOLUTE, so the `-MD` closure names repo paths `dep-closure.py` can keep
# (it resolves relative entries against the repo root or the depfile's dir —
# never against the compile's cwd).
_cc_resolve_cxx() {
    local target="$1" bin
    if [ -z "$target" ]; then
        command -v "${CXX:-c++}" 2>/dev/null || true
        return 0
    fi
    while IFS= read -r bin; do
        [ -x "$bin" ] && { printf '%s\n' "$bin"; return 0; }
    done < <(compgen -G "${NROS_HOME:-$HOME/.nros}/sdk/${target}-gcc/*/bin/${target}-g++" | sort -Vr)
    if "${target}-g++" --version >/dev/null 2>&1; then
        command -v "${target}-g++"
    fi
    return 0
}

cxx_compile_verdict() {
    local id="$1" dir="$2" target="$3"
    local src="$repo_root/$dir" staged="$out_root/$id"
    local argfile="$src/cases/$id.args"
    [ -f "$argfile" ] || { echo "cxx-compile-verdict: $id: no argument file $argfile" >&2; return 2; }
    echo "== cxx-compile-verdict: $id =="
    mkdir -p "$staged"
    rm -f "$staged/.verdict" "$staged"/verdict.* "$staged/deps.d"
    _cc_resolver_arg=""
    local args=() a
    while IFS= read -r a || [ -n "$a" ]; do
        case "$a" in ''|'#'*) continue ;; esac
        if [ -e "$src/$a" ]; then a="$src/$a"; fi
        args+=("$a")
    done < "$argfile"
    local cxx; cxx="$(_cc_resolve_cxx "$target")"
    if [ -z "$cxx" ]; then
        printf 'absent\n' > "$staged/verdict.tool"
        : > "$staged/verdict.stdout"
        printf 'no compiler for target %s (%s-g++ not in the SDK store or on PATH)\n' \
            "${target:-host}" "$target" > "$staged/verdict.stderr"
        printf '127\n' > "$staged/verdict.exit"
        _cc_last_rc=127
    else
        printf '%s\n' "$cxx" > "$staged/verdict.tool"
        _cc_capture "$staged" verdict "$cxx" "${args[@]}" -MD -MF "$staged/deps.d" -o /dev/null
    fi
    _cc_write_verdict_stamp "$staged" "$_cc_last_rc"
    echo "   recorded $staged/.verdict (exit=$_cc_last_rc, tool=$(cat "$staged/verdict.tool"))"
}

# fixture-script (issue 1656) — a build-stage proof whose recipe is a SCRIPT,
# kept as `<dir>/build.sh` so the row's `.inputsig` (which hashes `dir`) covers
# it. `build.sh <row-dir>` writes its artifacts and any `*.d` dep-info into the
# row dir and exits non-zero on a broken build; the stamp is written here, only
# on success, like every other builder's. `borrowed_e2e` is the one row: it
# had a script, a stamp and a test, and no row, so no lane built it and no
# probe could call it stale.
stage_and_script() {
    local id="$1" dir="$2"
    local staged="$out_root/$id"
    echo "== fixture-script: $id =="
    [ -f "$repo_root/$dir/build.sh" ] || {
        echo "fixture-script: $id: no $dir/build.sh" >&2
        return 2
    }
    mkdir -p "$staged"
    rm -f "$staged/.compile-ok"
    bash "$repo_root/$dir/build.sh" "$staged"
    nros_write_compile_ok "$staged"
    echo "   stamped $staged/.compile-ok"
}

while IFS=$'\x1f' read -r id builder dir pkg mdir target profiles output; do
    [ -n "$id" ] || continue
    _cc_rec="$id$(printf '\x1f')$builder$(printf '\x1f')$dir$(printf '\x1f')$pkg$(printf '\x1f')$mdir$(printf '\x1f')$target$(printf '\x1f')$profiles$(printf '\x1f')$output"
    if ! cc_row_reusable "$_cc_rec" "$out_root/$id"; then
        run_fixture "$out_root/$id" "$id" "$builder" stage_and_script "$id" "$dir"
        write_compile_check_sig "$_cc_rec" "$out_root/$id"
    fi
done < <(_lane_on fixture-script && compile_check_records fixture-script || true)

while IFS=$'\x1f' read -r id builder dir pkg mdir target profiles output; do
    [ -n "$id" ] || continue
    _cc_rec="$id$(printf '\x1f')$builder$(printf '\x1f')$dir$(printf '\x1f')$pkg$(printf '\x1f')$mdir$(printf '\x1f')$target$(printf '\x1f')$profiles$(printf '\x1f')$output"
    if ! cc_row_reusable "$_cc_rec" "$out_root/$id"; then
        run_fixture "$out_root/$id" "$id" "$builder" cxx_compile_verdict "$id" "$dir" "$target"
        write_compile_check_sig "$_cc_rec" "$out_root/$id"
    fi
done < <(_lane_on cxx-compile-verdict && compile_check_records cxx-compile-verdict || true)

cmake_n=0
_cc_cmake_rows="$( { _lane_on cmake-configure && compile_check_records cmake-configure; } || true)"
_lane_on cmake-configure || cmake_skipped="not in NROS_COMPILE_CHECK_LANES"
if [ -n "$_cc_cmake_rows" ]; then
    cmake_fixture_prereqs
    mkdir -p "$cmake_out"
    while IFS=$'\x1f' read -r id builder dir pkg mdir target profiles output; do
        [ -n "$id" ] || continue
        _cc_rec="$id$(printf '\x1f')$builder$(printf '\x1f')$dir$(printf '\x1f')$pkg$(printf '\x1f')$mdir$(printf '\x1f')$target$(printf '\x1f')$profiles$(printf '\x1f')$output"
        if ! cc_row_reusable "$_cc_rec" "$cmake_out/$id"; then
            run_fixture "$cmake_out/$id" "$id" "$builder" build_cmake_fixture "$id" "$dir"
            write_compile_check_sig "$_cc_rec" "$cmake_out/$id"
        fi
        cmake_n=$((cmake_n + 1))
    done <<< "$_cc_cmake_rows"
    # Phase 246 — the ThreadX `threadx_bringup_rv64` configure-only baker-audit
    # leg is retired with `NanoRosThreadxSystemCodegen.cmake`; the bare-metal
    # riscv64 typed-carrier examples (examples/rv-virt-threadx/{c,cpp}/*)
    # cover the real path.
fi

cxx_n=0
cxx_skipped=""
# Only when a snippet row is actually selected: the header build below is a
# `cargo build -p nros-cpp -p nros-c`, and every pool unit used to run it — for
# a cargo or cmake row too — because this branch asked only "is there a C++
# compiler" (issue 1656).
_cc_cxx_rows="$( { _lane_on cxx-syntax && compile_check_records cxx-syntax; } || true)"
_cc_cxxv_rows="$( { _lane_on cxx-syntax-verdict && compile_check_records cxx-syntax-verdict; } || true)"
if [ -n "$_cc_cxx_rows$_cc_cxxv_rows" ] && command -v "${CXX:-c++}" >/dev/null 2>&1; then
    # Issue 0034 — generate the per-build config headers the snippets need
    # (`nros_cpp_config_generated.h` / `nros_config_generated.h`). nros-cpp's /
    # nros-c's build.rs emit them under `target/nros-{cpp,c}-generated/` on a host
    # build; `cxx_syntax_check` then prepends those dirs. Best-effort: if the host
    # cargo build fails, the headers stay absent and the snippets that include
    # them leave no stamp (consuming test reports the gap per tier). The sizes
    # need not be exact — this is a `-fsyntax-only` check, not a link.
    # phase-489 W6 — the headers are an input to a row that BUILDS. When every
    # row this invocation holds is reusable (`cc_row_reusable`), nothing reads
    # them, and the cargo build below is the only work left in the unit.
    _cc_cxx_need=0
    while IFS=$'\x1f' read -r id builder dir pkg mdir target profiles output; do
        [ -n "$id" ] || continue
        cc_row_reusable "$id$(printf '\x1f')$builder$(printf '\x1f')$dir$(printf '\x1f')$pkg$(printf '\x1f')$mdir$(printf '\x1f')$target$(printf '\x1f')$profiles$(printf '\x1f')$output" \
            "$out_root/$id" >/dev/null || { _cc_cxx_need=1; break; }
    done <<< "$_cc_cxx_rows"$'\n'"$_cc_cxxv_rows"
fi
if [ -z "$_cc_cxx_rows$_cc_cxxv_rows" ]; then
    :
elif [ "${_cc_cxx_need:-1}" = 0 ]; then
    echo "== cxx-syntax: every row reusable — config headers not regenerated =="
    while IFS=$'\x1f' read -r id builder dir pkg mdir target profiles output; do
        [ -n "$id" ] || continue
        cc_row_reusable "$id$(printf '\x1f')$builder$(printf '\x1f')$dir$(printf '\x1f')$pkg$(printf '\x1f')$mdir$(printf '\x1f')$target$(printf '\x1f')$profiles$(printf '\x1f')$output" \
            "$out_root/$id" || true
        cxx_n=$((cxx_n + 1))
    done <<< "$_cc_cxx_rows"$'\n'"$_cc_cxxv_rows"
elif command -v "${CXX:-c++}" >/dev/null 2>&1; then
    echo "== generating nros-cpp / nros-c config headers for cxx-syntax =="
    # phase-361 W3 — `std` is EXPLICIT. `nros-c`/`nros-cpp` used to default to
    # it; now `default = []`, and this is a HOST build, so without asking the
    # build is `no_std` and dies on `#[panic_handler]` / "unwinding panics are
    # not supported without std". It failed into the `|| echo` below, which
    # loses the headers silently — the exact shape issue 0464 is about.
    #
    # `rmw-cffi` is load-bearing, not decoration. Both build scripts get
    # their sizes from `probe_nros_sizes`, which builds `nros` with the features
    # this command resolves; without the cffi runtime the probe returns
    # `EXECUTOR_SIZE = 0` and BOTH scripts then decline to write the header at
    # all ("no RMW backend means no executor sizes to ship"). The build still
    # exits 0, so the `|| echo` below never fires, and the three snippets that
    # reach `nros.hpp` fail against the committed stub:
    #
    #   nros_config_generated.h:37:2: error: #error "must be supplied per-build"
    #   polling_action_server.hpp:231:44: error: NROS_CPP_RAW_ACTION_SERVER_OPAQUE_U64S was not declared
    #
    # That was every scheduled run's `rclcpp_node_options`,
    # `subscription_with_info` and `spin_until_future_complete`. It read as a
    # CI-only fault and was not: on a developer machine the headers are left
    # over from some other build that DID select a backend, so the lane passes
    # on residue. Issue 1031. (This named `nros-cpp/rmw-zenoh-cffi` until
    # phase-506 W4d removed it — the API crates name no backend, RFC-0071 D9 —
    # and `rmw-cffi`, which it implied, is what the executor sizes need.)
    ( cd "$repo_root" && nros_cargo_placed "$cc_placed" nros-cpp nros-c -- build -q -p nros-cpp -p nros-c \
        --features nros-cpp/alloc,nros-cpp/env,nros-cpp/log,nros-cpp/platform-posix,nros-cpp/ros-humble,nros-cpp/rmw-cffi ) \
        || echo "cxx-syntax: config-header generation build failed (snippets needing them will skip)" >&2
    # A build that exits 0 having written nothing is the case the `||` above
    # cannot see. Say so — the snippets fail either way, but their error is
    # `#error "must be supplied per-build"` twenty frames into a header, which
    # names the stub rather than the step that was supposed to replace it.
    for _h in cpp-config-header c-config-header; do
        _h="$(nros_locate_artifact "$_h" --placed-dir "$cc_placed")" || _h="<nros locate artifact $_h failed>"
        [ -f "$_h" ] || echo "cxx-syntax: config-header generation produced NO $_h \
(the build succeeded) — snippets including it will fail against the committed stub" >&2
    done
    while IFS=$'\x1f' read -r id builder dir pkg mdir target profiles output; do
        [ -n "$id" ] || continue
        _cc_rec="$id$(printf '\x1f')$builder$(printf '\x1f')$dir$(printf '\x1f')$pkg$(printf '\x1f')$mdir$(printf '\x1f')$target$(printf '\x1f')$profiles$(printf '\x1f')$output"
        if ! cc_row_reusable "$_cc_rec" "$out_root/$id"; then
            run_fixture "$out_root/$id" "$id" "$builder" cxx_syntax_check "$id"
            write_compile_check_sig "$_cc_rec" "$out_root/$id"
        fi
        cxx_n=$((cxx_n + 1))
    done <<< "$_cc_cxx_rows"
    while IFS=$'\x1f' read -r id builder dir pkg mdir target profiles output; do
        [ -n "$id" ] || continue
        _cc_rec="$id$(printf '\x1f')$builder$(printf '\x1f')$dir$(printf '\x1f')$pkg$(printf '\x1f')$mdir$(printf '\x1f')$target$(printf '\x1f')$profiles$(printf '\x1f')$output"
        if ! cc_row_reusable "$_cc_rec" "$out_root/$id"; then
            run_fixture "$out_root/$id" "$id" "$builder" cxx_syntax_check "$id" verdict
            write_compile_check_sig "$_cc_rec" "$out_root/$id"
        fi
        cxx_n=$((cxx_n + 1))
    done <<< "$_cc_cxxv_rows"
else
    _unmet_lane_prereq "cxx-syntax: no C++ compiler (${CXX:-c++})"
fi

# cargo-check of an existing example dir for a cross target (id : dir : target).
# Proves an example's `nros::main!()` emit type-checks WITHOUT linking — for
# examples that intentionally don't link standalone (e.g. talker-embassy lacks
# the board memory layout). Stamped into build/compile-check (same resolver).
# Gated on the rust target being installed; absent → no stamp → test skips.
cargo_check_n=0
cargo_check_fail_n=0
while IFS=$'\x1f' read -r id builder dir pkg mdir target profiles output; do
    [ -n "$id" ] || continue
    # Only the target-bearing cargo-check rows reach here; the staged ones ran above.
    [ -n "$target" ] || continue
    [ -d "$repo_root/$dir" ] || _unmet_lane_prereq "cargo-check: example dir missing for $id: $dir"
    if ! grep -qx "$target" <<<"$(rustup target list --installed 2>/dev/null)"; then
        _unmet_lane_prereq "cargo-check: rust target $target not installed (needed by $id; rustup target add $target)"
    fi
    echo "== cargo-check: $id ($target) =="
    mkdir -p "$out_root/$id"
    rm -f "$out_root/$id/.compile-ok"
    NROS_REPO_ROOT="$repo_root" nros_seed_leaf_lock "$repo_root/$dir"
    if ( cd "$repo_root/$dir" && cargo check --target "$target" ); then
        nros_write_compile_ok "$out_root/$id"
        echo "   stamped $out_root/$id/.compile-ok"
        write_compile_check_sig "$id$(printf '\x1f')$builder$(printf '\x1f')$dir$(printf '\x1f')$pkg$(printf '\x1f')$mdir$(printf '\x1f')$target$(printf '\x1f')$profiles$(printf '\x1f')$output" "$out_root/$id"
        cargo_check_n=$((cargo_check_n + 1))
    else
        echo "   cargo-check FAILED for $id (no stamp)" >&2
        cargo_check_fail_n=$((cargo_check_fail_n + 1))
    fi
done < <(_lane_on cargo-check-target && compile_check_records cargo-check || true)

# px4 xrce companion examples (#102 / #136 debt). Compile-check only: the
# runtime needs PX4 SITL + a Micro-XRCE-DDS agent, but the generated CDR
# bindings must at least type-check. `px4_msgs` is generated from the vendored
# PX4-Autopilot `.msg` tree by `nros generate-px4-msgs` (no ament/pip dep, just
# the submodule) into each example's gitignored `generated/`. Gated on that
# submodule being checked out; absent → no stamp → the coverage gate keeps
# these as tracked leaves rather than a silent gap.
PX4_XRCE_EXAMPLES=(
    "px4_probe:examples/px4/rust/companion/px4-probe"
    "px4_stub:examples/px4/rust/companion/px4-stub"
    "px4_offboard_companion:examples/px4/rust/companion/offboard-companion"
)
# shellcheck source=scripts/build/fixtures-target-dir.sh
source "$repo_root/scripts/build/fixtures-target-dir.sh"

px4_autopilot_dir="$repo_root/third-party/px4/PX4-Autopilot"
px4_n=0
px4_skipped=""
px4_fail_n=0
if _cc_px4_selected; then
    [ -d "$px4_autopilot_dir/msg" ] || _unmet_lane_prereq \
        "px4: PX4-Autopilot submodule absent (git submodule update --init third-party/px4/PX4-Autopilot)"
    nros_cli_bin >/dev/null 2>&1 || _unmet_lane_prereq "px4: no nros CLI (just setup-cli, or source ./activate.sh)"
    # issue 0520 — this script is invoked ONCE PER COMPILE-CHECK UNIT (87 of them
    # under `build-test-fixtures lane=all`, in parallel), and every invocation
    # regenerates px4_msgs into the SAME three `<leaf>/generated` dirs. The
    # generator stages the `.msg` tree through `<output>/.px4_msg_stage` and
    # `remove_dir_all`s it on the way out, so concurrent runs delete each other's
    # staging mid-copy. It surfaces as a SOURCE file that plainly exists:
    #
    #     Error: stage .../PX4-Autopilot/msg/GpsDump.msg
    #     Caused by: No such file or directory (os error 2)
    #
    # 15 different `.msg` names across one run, all 201 present on disk. A
    # repo-level advisory lock makes the second invocation queue instead of
    # clobbering the first — the same idiom, and the same reasoning, as the
    # zephyr fixture build lock. flock-absent hosts skip it (best-effort).
    # The lock wraps the CODEGEN CALL ONLY. The `cargo check` below is per-leaf,
    # touches no shared staging, and is the long pole — holding the lock across
    # it would serialize 87 units on nothing.
    # RFC-0070 R1 — the ONE derivation, never a hand-spelled cache path
    # (`check-build-root` gates it). Same shape as the zephyr build lock.
    px4_lockfile="$(nros_build_dir "$NROS_KIND_PX4_MSGS_CODEGEN").lock"
    mkdir -p "$(dirname "$px4_lockfile")"
    px4_gen() {
        # `flock <file> <command>` — the FILE form. NOT `flock 8 <command>`:
        # with a command argument flock treats its first operand as a PATH, not
        # a file descriptor, so that spelling silently created and locked a file
        # named `8` in the cwd. It excluded correctly (same relative path, same
        # cwd) and left an empty `./8` in the repo root as the only evidence.
        if command -v flock >/dev/null 2>&1; then
            flock "$px4_lockfile" nros generate-px4-msgs --px4 "$1" --output "$2"
        else
            nros generate-px4-msgs --px4 "$1" --output "$2"
        fi
    }
    for entry in "${PX4_XRCE_EXAMPLES[@]}"; do
        id="${entry%%:*}"; dir="${entry#*:}"
        [ -z "$id_filter" ] || [ "$id_filter" = "$id" ] || continue
        [ -d "$repo_root/$dir" ] || _unmet_lane_prereq "px4: example dir missing for $id: $dir"
        echo "== px4-compile-check: $id =="
        if ! px4_gen "$px4_autopilot_dir" "$repo_root/$dir/generated"; then
            echo "   px4_msgs codegen FAILED for $id (no stamp)" >&2
            px4_fail_n=$((px4_fail_n + 1))
            continue
        fi
        # issue 0546 — SYNC before checking. These leaves name the runtime by
        # REGISTRY name (`nros = { version = "*" }`), which is normal for an
        # example leaf here: `nros configure` writes the `.cargo/config.toml` whose
        # `[patch.crates-io]` redirects those names at in-repo paths (RFC-0048
        # W9). This block codegen'd `generated/px4_msgs` and then checked
        # WITHOUT syncing, so `version = "*"` resolved the only way left to it —
        # against the public crates.io index:
        #
        #     error: no matching package named `nros` found
        #     location searched: crates.io index
        #
        # No `.cargo/config.toml` exists for these leaves in the repository
        # (`git ls-files examples/px4 | grep -c cargo` is 0), so this was not a
        # host quirk: every checkout that ran the px4 compile-check hit it, and
        # the bindings this block exists to type-check never once did.
        px4_cli="${NROS_CLI_BIN:-$(nros_cli_bin 2>/dev/null || true)}"
        if [ -z "$px4_cli" ]; then
            echo "   px4: nros CLI not found — cannot sync $id (just setup-cli)" >&2
            px4_fail_n=$((px4_fail_n + 1))
            continue
        fi
        if ! ( cd "$repo_root/$dir" && "$px4_cli" configure >/dev/null ); then
            echo "   nros configure FAILED for $id (no stamp)" >&2
            px4_fail_n=$((px4_fail_n + 1))
            continue
        fi
        mkdir -p "$out_root/$id"
        rm -f "$out_root/$id/.compile-ok"
        # phase-340 P2 — pass a `--target-dir`, never the leaf's default.
        #
        # This was a bare `cargo check`, which writes `<leaf>/target/`. That is
        # the exact defect `check-example-leaf-target-dirs` was written for (the
        # freertos `cd <leaf> && cargo build` case), and its STATIC scan could
        # not see it: `dir` here comes from the `"id:path"` entries of
        # `PX4_LEAVES`, so the "variable assigned a value containing examples/"
        # heuristic never fires. The gate's new EXISTENCE half is what caught it
        # — three `examples/px4/rust/companion/*/target` dirs on disk while the
        # command scan reported OK (issue 0196's shape: coverage narrower than
        # the rule).
        #
        # Derived, not a literal, per CLAUDE.md: one group for the host
        # platform, shared with every other cargo fixture at that coordinate.
        # Nothing reads these artifacts — the contract is the `.compile-ok`
        # stamp below — so there is no test-side locator to move with it.
        px4_tdir_flag="$(nros_fixture_target_dir_flag linux)"
        # shellcheck disable=SC2086
        if ( cd "$repo_root/$dir" && cargo check $px4_tdir_flag ); then
            nros_write_compile_ok "$out_root/$id" --resolver
            echo "   stamped $out_root/$id/.compile-ok"
            px4_n=$((px4_n + 1))
        else
            echo "   cargo-check FAILED for $id (no stamp)" >&2
            px4_fail_n=$((px4_fail_n + 1))
        fi
    done

    # issue 0738 — the C++ emitter and the bridge that consumes it were built by
    # NO lane: `just px4 build-bridge-example` had exactly one grep hit, its own
    # definition. So `generate-px4-msgs --lang cpp`, the headers it writes, the
    # `_types.rs`/`_exports.rs` FFI bodies and the crate that includes them could
    # all break with nothing to say so — and issue 0360 already flags that output
    # as a per-variant artifact that must stay paired with its archive.
    #
    # Stages [1/4] and [2/4] of that recipe ONLY. Stage [4/4] is a PX4 SITL
    # `make`, which is far too heavy for a per-change tier and stays on demand;
    # the codegen risk is not there, it is in the emitter and the header shape.
    # What this adds:
    #   1. generate for the bridge's topic set          — the emitter runs
    #   2. compile the generated .hpp standalone (1 TU) — the header parses
    #   3. cargo check the FFI crate                    — the Rust bodies match
    #
    # `debug_key_value` mirrors the recipe's default topic. It does not have to
    # match it — the FFI `build.rs` globs whatever the generator wrote, which is
    # the whole reason the topic list is not restated in the crate.
    px4_bridge_dir="$repo_root/examples/px4/cpp/bridge"
    if { [ -z "$id_filter" ] || [ "$id_filter" = px4_bridge_ffi ]; } \
        && { [ -d "$px4_bridge_dir/ffi" ] || _unmet_lane_prereq "px4: $px4_bridge_dir/ffi missing"; }; then
        id="px4_bridge_ffi"
        echo "== px4-compile-check: $id =="
        bridge_gen="$(nros_build_dir "$NROS_KIND_PX4_MSGS_CODEGEN")/bridge-cpp"
        bridge_ok=1
        # issue 0742 — the CRITICAL SECTION is the whole block, not the
        # generator call. This script runs once per compile-check unit, in
        # parallel (32 of them on `lane=linux`), and every one of them drives
        # this same `bridge-cpp` path: the `rm -rf` below deletes a sibling's
        # output, its `.px4_msg_stage` and the headers a third one is about to
        # read. The lock that used to wrap only `nros generate-px4-msgs` left
        # all three outside it, so the failures land on files that plainly
        # exist:
        #
        #     Error: write header for DebugKeyValue: No such file or directory
        #     Error: read message file .../.px4_msg_stage/msg/DebugKeyValue.msg
        #     rm: cannot remove '.../.px4_msg_stage/msg': Directory not empty
        #     cc1plus: fatal error: .../debug_key_value.hpp: No such file
        #
        # Extending the lock is nearly free here, unlike the Rust path above
        # where the note about not serializing 87 `cargo check`s belongs: this
        # generates ONE message, syntax-checks ONE header, and its `cargo check`
        # is already serialized by cargo's own build-directory lock (the run log
        # is full of "Blocking waiting for file lock on build directory").
        _px4_bridge_locked=0
        if command -v flock >/dev/null 2>&1; then
            exec 9>"$px4_lockfile"
            flock 9 && _px4_bridge_locked=1
        fi
        rm -rf "$bridge_gen"; mkdir -p "$bridge_gen"
        nros generate-px4-msgs --px4 "$px4_autopilot_dir" --lang cpp \
            --ros-edition jazzy --topics debug_key_value -o "$bridge_gen" || bridge_ok=0
        [ "$bridge_ok" = 1 ] || echo "   px4_msgs C++ codegen FAILED for $id (no stamp)" >&2

        # The header must PARSE on its own. A generated header that only compiles
        # inside the bridge's own TU is the shape that breaks a consumer nobody
        # is building — `-fsyntax-only`, no link, no PX4 headers needed.
        if [ "$bridge_ok" = 1 ]; then
            cxx="${CXX:-c++}"
            if command -v "$cxx" >/dev/null 2>&1; then
                # The include set a PX4 module actually gets, read off the one
                # file that defines it (`_NROS_PX4_INCLUDES` in
                # integrations/px4/NanoRosPx4Module.cmake) rather than restated
                # here — that file's own comment records being born with the
                # wrong paths, which is the argument against a second copy. Only
                # the two the generated headers reach are needed; parsing the
                # cmake list for a syntax check would be more machinery than the
                # check, so the pair is named with a pointer to its source.
                # The sizes header is the COMMITTED snapshot, selected by
                # `-DNROS_CONFIG_BUILDLESS` — this is a buildless syntax check,
                # which is what the snapshot is for (issue 1569; the same
                # spelling `api_parity/extract_cxx.py` uses). It used to probe
                # `$repo_root/target/nros-{c,cpp}-generated`, a location only some
                # EARLIER build happens to write: absent there, every generated
                # header failed `rclc/detail/nros_config_generated.h: No such file`, a
                # defect the builder's PX4-absent skip had hidden until issue
                # 1651 provisioned the tree. The cargo check below compiles the
                # real per-build headers.
                bridge_incs=(
                    -DNROS_CONFIG_BUILDLESS
                    -I "$bridge_gen"
                    -I "$repo_root/packages/api/nros-cpp/include"
                    -I "$repo_root/packages/api/nros-c/include"
                    -I "$repo_root/packages/platform/nros-platform-api/include"
                )
                for hpp in "$bridge_gen"/px4_msgs/msg/*.hpp; do
                    [ -f "$hpp" ] || continue
                    case "$(basename "$hpp")" in px4_msgs_msg_*) continue ;; esac
                    if ! "$cxx" -std=c++17 -fsyntax-only "${bridge_incs[@]}" "$hpp"; then
                        echo "   generated header does not compile: $hpp" >&2
                        bridge_ok=0
                    fi
                done
            else
                echo "   px4: no C++ compiler ($cxx) — cannot syntax-check the generated headers" >&2
                bridge_ok=0
            fi
        fi

        if [ "$bridge_ok" = 1 ]; then
            mkdir -p "$out_root/$id"
            rm -f "$out_root/$id/.compile-ok"
            # phase-340 P2 — a derived group dir, never the leaf's `target/`.
            # The RECIPE deliberately uses the leaf default because PX4's make is
            # handed that archive path; a compile-check produces no artifact
            # anyone reads, so it has no reason to write there.
            bridge_tdir_flag="$(nros_fixture_target_dir_flag linux)"
            # shellcheck disable=SC2086
            # issue 2046 — `nros-serdes` is a NAMED dependency; its in-tree
            # path comes from the central patch table, as for every leaf.
            nros_ensure_central_patch
            if ( cd "$px4_bridge_dir/ffi" \
                 && NROS_PX4_BRIDGE_GEN="$bridge_gen" cargo check $bridge_tdir_flag \
                        --config "$repo_root/nros-patch.toml" ); then
                nros_write_compile_ok "$out_root/$id"
                echo "   stamped $out_root/$id/.compile-ok"
                px4_n=$((px4_n + 1))
            else
                echo "   cargo-check FAILED for $id (no stamp)" >&2
                px4_fail_n=$((px4_fail_n + 1))
            fi
        else
            px4_fail_n=$((px4_fail_n + 1))
        fi
        # End of issue 0742's critical section — everything above reads or
        # writes the shared `bridge-cpp` tree, including the `cargo check`,
        # which reaches it through `NROS_PX4_BRIDGE_GEN`.
        if [ "$_px4_bridge_locked" = 1 ]; then
            flock -u 9
            exec 9>&-
        fi
    fi
else
    px4_skipped="not selected"
fi

# phase-319 W2 — counts come from the manifest now, not from array lengths.
check_n="$(compile_check_records cargo-check | wc -l)"
verdict_n="$(( $(compile_check_records cargo-check-verdict | wc -l) + $(compile_check_records cmake-configure-verdict | wc -l) + $(compile_check_records cxx-compile-verdict | wc -l) ))"
build_n="$(compile_check_records cargo-build | wc -l)"
# Issue 0695 — a lane that was SKIPPED says so here. `cmake=0` used to be the
# summary for "skipped every one of them" AND for "there were none to build",
# and a reader downstream cannot tell those apart from an artifact that isn't
# there either way.
echo "fixtures built (check=$check_n verdict=$verdict_n build=$build_n cmake=$(_lane_count "$cmake_n" "$cmake_skipped") cxx=$(_lane_count "$cxx_n" "$cxx_skipped") cargo-check=$cargo_check_n px4=$(_lane_count "$px4_n/$((px4_n + px4_fail_n))" "$px4_skipped"))."
# Issue 1758 — a selected row that failed to build fails the invocation. These
# two counted failures and printed them, and the script still exited 0.
if [ $((cargo_check_fail_n + px4_fail_n)) -gt 0 ]; then
    echo "compile-check: FAILED — $cargo_check_fail_n cargo-check and $px4_fail_n px4 row(s) did not build" >&2
    exit 1
fi
