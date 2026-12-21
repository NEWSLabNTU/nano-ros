#!/usr/bin/env bash
# Build every copy-out template the way a user gets it — by copying it out.
#
# Issue 1108 / phase-452 W1.
#
# `examples/templates/` is the one part of the tree whose contents are COPIED by
# a stranger. Being wrong there is replicated rather than merely observed, and
# until now nothing built them: `check-example-cargo-dirs` and
# `check-workspace-root-build-files` ask static questions about the files, and a
# template can satisfy both while `nros build` refuses it outright.
#
# It was not hypothetical. The first run of this script found
# `multi-package-workspace` declaring `<depend>nano-ros</depend>` in two
# package.xml files — a name that resolves to nothing (`[prereq.nros]` is the
# key, and `nano-ros` with a hyphen is not even a legal ROS package name), so
# `nros build --workspace` failed at dependency resolution. Two static gates and
# a colcon-parity job had been green over it since the template was written.
#
# ## Copying out is the point
#
# A template built IN PLACE is not the thing a user gets. In place it can reach
# the repo root's `Cargo.toml`, a `.cargo/config.toml` above it, a sibling's
# `generated/`, or a file nobody committed. So the copy is made from
# `git ls-files` — the TRACKED set, which is what a clone hands over — with
# WORKTREE content, so a contributor editing a template tests the edit rather
# than HEAD. An untracked file a template has come to depend on therefore shows
# up here as a build failure, which is the report we want.
#
# ## Which templates — and which PROJECTS inside them
#
# DISCOVERED, never listed. A template is buildable iff some tracked
# `system.toml` under it declares an `[image.<id>]` — that is exactly the
# question `nros build` asks (RFC-0098 D3), so this cannot drift from it.
# Templates that declare none are REPORTED as skipped with that reason, never
# silently dropped.
#
# The unit that gets BUILT is the PROJECT, not the template (issue 1764). A
# workspace template's bringups sit under `src/` and belong to the template
# root, which `nros build --workspace` discovers. A template can also hold
# self-contained SUB-PROJECTS: phase-482 W3 gave `cpp-port-minimal-publisher`
# `mps2-an385-freertos/` and `zephyr/`, each a leaf with its own
# `CMakeLists.txt` and `system.toml`, and no `system.toml` at the root. Building
# the root then failed with "declares no `[image.*]`". The first repair counted
# only `board = "linux"` images, which turned the gate green by checking
# neither sub-project. The rule is now one function,
# `scripts/lib/template_projects.py`: a `system.toml` under a `src/` component
# belongs to the directory above it, anything else to its own directory.
#
# The whole template is still what gets copied — a sub-project reaches
# `../src/minimal_publisher.cpp`, which is exactly the kind of dependency a copy
# has to carry — and the build runs in the project's directory INSIDE the copy.
#
# ## Host and cross projects
#
# A project whose images are all `board = "linux"` is built the way a user
# builds a workspace: `nros configure` + `nros build --workspace`.
#
# A CROSS project is built by the road its board DECLARES, every parameter read
# from data rather than spelled here:
#
# * `nros dev image board-facts` resolves the board's descriptor and the SDK roots the
#   leaf's own `[board_config.*] sdk` names (`{env:FREERTOS_DIR}`).
# * A descriptor with `[board.cmake] toolchain_file` is a CMake leaf: the leaf's
#   own `CMakeLists.txt`, configured with that toolchain — the C/C++ road the
#   getting-started pages document. (`nros build` in a single-package CMake leaf
#   is issues 1296/1308, so it is not the road here.)
# * A descriptor with `[board.zephyr] west_board` is a Zephyr leaf: `nros build`
#   in the leaf, against the west workspace `scripts/lib/zephyr-workspace.sh`
#   resolves. The board package carries the board's Kconfig and the image's
#   `os_config` the rest, so the leaf's data is its whole west build (issue
#   1782, which until then made this arm a NOT VERIFIED even with Zephyr
#   installed).
# * Any other board is a FAIL naming it, so a new kind of sub-project forces a
#   decision here instead of being skipped by default.
#
# A missing precondition — an SDK root that is unset or empty, a cross compiler
# the toolchain file cannot resolve, no Zephyr workspace — is a NAMED skip
# through `nros_check_unverified`: the `nros_check_skip` ledger, so the lane's
# closing line lists it, and a FAIL under `NROS_CHECK_SKIP_STRICT=1`. Never a
# pass: a sub-project nobody built has verified nothing.
#
# ## What counts as built
#
# rc=0 alone is vacuous — a builder that configures and links nothing also
# exits 0. The artifact predicate is: at least one ELF executable under the
# copy's `build/` that is not a CMake compiler probe, a cargo build script, a
# dep/incremental artifact or a metadata probe. Measured, the templates that
# build produce THREE different spellings —
# `build/<deploy>/cmake/<image>_entry`, `build/<deploy>/cmake/pkg/<pkg>/<pkg>`
# and `build/<deploy>/<image>_entry/target/debug/<image>_entry` — and a
# template that fails produces none. Three spellings, one predicate, which is
# why the predicate asks "is it an ELF this build made" rather than naming a
# path: a fourth road needs no arm here.
#
# `--self-test` is the negative control: it breaks a copy the same way the real
# defect did and requires this script to report FAIL. A checker that has never
# been seen to fail is not evidence.
#
# ## Shards (phase-489 W8)
#
# `--shard <k>/<n>` builds one share of the run, so a lane can spread the gate
# over n runners. The UNITS are every discovered project (by label), every
# scaffold (`scaffold:<board>`) and the self-test (`@self-test`).
# `scripts/build/gate-shard.py` splits them, and that split puts every unit in
# exactly one shard. `.config/template-copy-out-weights.txt` decides only the
# balance. So the n shards together build exactly what one unsharded run
# builds, and a new template lands in some shard without anyone listing it.
# `--preload-last <unit>` charges the last shard with work it runs outside
# this gate (the merge-queue job's `ament-census-sizing`).
#
# ## Parts (issue 2219)
#
# `--part zephyr` keeps only the units that build on the Zephyr road, and
# `--part no-zephyr` keeps every other unit. A unit's part is DERIVED by the
# same predicate that picks its road (`cross_road`), never listed, so a new
# Zephyr template joins the Zephyr part without anyone naming it. The two parts
# are complements, so together they build every unit exactly once, and
# `--shard` splits whatever part it is given. The merge queue runs the
# Zephyr part on a runner that has a west workspace and the rest as three
# shards on runners that do not. A project whose boards span both parts is
# refused rather than guessed. A unit that reaches the Zephyr road inside the
# `no-zephyr` part (a scaffold board, which has no project to classify before
# it is scaffolded) FAILS, because a skip there is exactly the gap issue 2219
# found: five projects NOT VERIFIED on every run, on a lane that read green.
#
# ## A run that built nothing
#
# A run that had at least one unit in scope and built none of them FAILS,
# whatever the reason each was skipped. Every unit it skipped is already in the
# ledger, but the lane's green would still say the copies were verified, and
# none were (issue 2219).
#
# Usage: check-template-copy-out.sh [--list | --self-test] [template-name ... | scaffold]
#        check-template-copy-out.sh [--part zephyr|no-zephyr] [--shard <k>/<n> [--preload-last <unit>]]
#
# `scaffold` names the workspaces `nros new --board` writes (see
# SCAFFOLD_BOARDS); with no names, templates and scaffolds are all built.
set -uo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$repo_root" || exit 2

# GitHub #7280 -- a failed metadata probe is a failure here however this
# script is started. `just` exports refuse (issue 2608), but a direct
# `bash scripts/check-template-copy-out.sh` would get the CLI's interactive
# default, `warn`, and pass a copy whose probe failed. An explicit setting wins.
export NROS_PROBE_FAILURE="${NROS_PROBE_FAILURE:-refuse}"

# shellcheck source=scripts/lib/grep-q.sh
. "$repo_root/scripts/lib/grep-q.sh"
# shellcheck source=scripts/lib/deadline.sh
. "$repo_root/scripts/lib/deadline.sh"
# shellcheck source=scripts/build/check-skip.sh
. "$repo_root/scripts/build/check-skip.sh"
# shellcheck source=scripts/build/gate-scratch.sh
. "$repo_root/scripts/build/gate-scratch.sh"
# shellcheck source=scripts/build/gate-units.sh
. "$repo_root/scripts/build/gate-units.sh"
# shellcheck source=scripts/build/cmake-cache-guard.sh
. "$repo_root/scripts/build/cmake-cache-guard.sh"
# shellcheck source=scripts/build/copy-out-cmake.sh
. "$repo_root/scripts/build/copy-out-cmake.sh"

templates_dir="examples/templates"
gate="template-copy-out"

# Sub-projects with an OPEN issue saying their copy does not build, keyed by
# project label, valued by the reason the skip ledger prints. Each row names
# its issue and is deleted by the change that closes it.
# Empty since issue 2140 (zephyr-byo/app) closed.
declare -A KNOWN_UNBUILDABLE=()

# Every tracked template DIRECTORY, one per line. `NF > 3` is what makes it a
# directory rather than a file: `examples/templates/README.md` has three fields
# and is not a template, and reporting it as one made the skip list read as if
# the tree had two more templates than it has.
discover_templates() {
    git ls-files "$templates_dir" \
        | awk -F/ 'NF > 3 { print $3 }' \
        | sort -u
}

# Print `<project>\t<image>\t<board>` for every image a template declares,
# `<project>` relative to the template (`.` for its root). ONE function decides
# which project a `system.toml` belongs to — see the header and issue 1764.
template_images() {
    local tmpl="$1" files rc=0
    # Issue 1249: a status meant to be inspected is captured, never lost in an
    # argument-position `$(…)`.
    files="$(git ls-files "$templates_dir/$tmpl")" || rc=$?
    [ "$rc" -eq 0 ] || return 2
    local -a list=()
    mapfile -t list <<< "$files"
    python3 "$repo_root/scripts/lib/template_projects.py" "$templates_dir/$tmpl" "${list[@]}"
}

# The distinct projects of a template, one per line (`.` sorts first). Returns
# 1 when the template declares no image at all.
template_projects() {
    local tmpl="$1" rows rc=0
    rows="$(template_images "$tmpl")" || rc=$?
    [ "$rc" -eq 0 ] || return 2
    [ -n "$rows" ] || return 1
    printf '%s\n' "$rows" | cut -f1 | sort -u
}

# The boards of the images a bare `nros build` builds in one project, one per
# line: its bringups' `[system] default_images`, or every image when none lists
# one (`template_projects.py` marks them by `nros build`'s own rule). #7208 --
# this read EVERY `[image.*]`, so a cross image a template builds only by name
# (`nros build freertos`) was charged to this lane as if a bare build made it.
project_boards() {
    local tmpl="$1" proj="$2" rows rc=0
    rows="$(template_images "$tmpl")" || rc=$?
    [ "$rc" -eq 0 ] || return 2
    printf '%s\n' "$rows" | awk -F'\t' -v p="$proj" '$1 == p && $4 == "default" { print $3 }' | sort -u
}

# `<tmpl>` for the root project, `<tmpl>/<proj>` for a sub-project.
project_label() {
    if [ "$2" = "." ]; then printf '%s' "$1"; else printf '%s/%s' "$1" "$2"; fi
}

# Copy a template's TRACKED files, with worktree content, into <dest>.
copy_out() {
    local tmpl="$1" dest="$2" f
    mkdir -p "$dest" || return 1
    while IFS= read -r f; do
        mkdir -p "$dest/$(dirname "$f")" || return 1
        cp -p "$f" "$dest/$f" || return 1
    done < <(git ls-files "$templates_dir/$tmpl")
}

# True when <file> starts with the ELF magic.
#
# Hex, not `od -c`. The first spelling of this compared against `\0177ELF`,
# and `od -An -c` emits `177ELF` — no backslash — so the predicate could never
# return true and every template would have been reported as "built nothing".
# It survived the negative control because that control breaks a package.xml,
# which fails at the BUILD arm and never reaches this one: the self-test's
# reach was narrower than the rule it was written for. `classifier_self_test`
# below is the arm that covers it.
is_elf() {
    [ "$(head -c 4 "$1" 2>/dev/null | od -An -tx1 | tr -d ' \n')" = "7f454c46" ]
}

# ELF executables the build produced, excluding the toolchain's own scaffolding.
built_artifacts() {
    local ws="$1"
    [ -d "$ws/build" ] || return 0
    find "$ws/build" -type f -executable 2>/dev/null \
        | grep -v -e '/CMakeFiles/' \
                  -e '/build-script-build$' \
                  -e '/build_script_build' \
                  -e '/deps/' \
                  -e '/incremental/' \
                  -e '/nros-metadata/' \
        | while IFS= read -r f; do
              is_elf "$f" && printf '%s\n' "$f"
          done
}

# A C or C++ image opens its executor over its OWN storage, so it must not
# also link the Rust default executor backing, a named `.bss` static sized
# for a default executor. A regression made every C and C++ image link both:
# the book's FreeRTOS C tutorial overflowed RAM by 89,672 bytes and C++ images
# on S32Z270 by up to 928,388. A unit test cannot see a link-time fact, and
# these copy-out builds are the C++ cross images the merge queue already
# links, so the check costs one `nm` per artifact.
#
# Reads `nm` text on stdin. Prints the leaked symbol lines and returns 1 when
# the image holds its own storage AND the static. Returns 0 when it holds its
# own storage and not the static. Returns 2 when it holds neither storage
# symbol (a Rust image, or a host tool), which is outside the rule: a Rust
# image's default open is what the static is for. Returns 3 when `grep`
# itself failed, which the caller reports instead of reading it as a verdict.
#
# The static is matched by its MANGLED path (`7backing16EXECUTOR_BACKING`,
# in both the v0 and the legacy scheme), never by the bare word. A Zephyr
# image also carries `CONFIG_NROS_EXECUTOR_BACKING_BYTES`, an absolute Kconfig
# symbol, and a bare match would fail every one of them.
executor_backing_leak() {
    local syms
    syms="$(cat)"
    local has=0
    nros_grep_q '__nros_executor_storage\|GlobalStorageHolder.*7storageE' <<<"$syms" || has=$?
    case "$has" in
        0) ;;
        1) return 2 ;;
        *) return 3 ;;
    esac
    local leaked
    leaked="$(grep -e '7backing16EXECUTOR_BACKING' <<<"$syms" || true)"
    if [ -n "$leaked" ]; then
        printf '%s\n' "$leaked"
        return 1
    fi
    return 0
}

# The ELF header's `e_machine` (two bytes at offset 18), as hex.
elf_machine() {
    od -An -tx1 -j18 -N2 "$1" 2>/dev/null | tr -d ' \n'
}

# Every CROSS artifact of one unit, through `executor_backing_leak`. Prints
# what it checked; returns 1 if any C/C++ image leaks the static.
#
# Cross only: the rule is about a target's RAM. A unit's host-built helpers
# (the entity census's `build/census-host/` binary) are not deployed, so this
# check does not read them; `executor_backing_link` in nros-tests holds the
# same rule for a host image. "Cross" is an `e_machine` that differs from the
# host's own (read off this shell's binary), so no architecture is named here.
#
# A host `nm` reads the cross ELFs too (GNU binutils' generic ELF reader).
# Without `nm` the check is recorded as unverified rather than passed.
check_executor_backing() {
    local label="$1" arts="$2" f out rc bad=0 clean=0 host_machine
    if ! command -v nm >/dev/null 2>&1; then
        nros_check_unverified "$gate" "$label: no \`nm\` on PATH, so the executor-backing check could not read its images" || true
        return 0
    fi
    host_machine="$(elf_machine "$(command -v bash)")"
    while IFS= read -r f; do
        [ -n "$f" ] || continue
        [ "$(elf_machine "$f")" != "$host_machine" ] || continue
        # The symbol table is captured first, so a failing `nm` is its own
        # verdict and can never pass through a pipeline as a leak or a pass.
        local syms
        if ! syms="$(nm "$f" 2>&1)"; then
            bad=1
            echo "  $label: FAIL — \`nm\` could not read $f, so its executor backing is unchecked:" >&2
            printf '%s\n' "$syms" | sed 's/^/        /' >&2
            continue
        fi
        rc=0
        out="$(executor_backing_leak <<<"$syms")" || rc=$?
        case "$rc" in
            0) clean=$((clean + 1)) ;;
            1)
                bad=1
                echo "  $label: FAIL — $f opens its executor over its own storage and" >&2
                echo "      ALSO links the Rust default executor backing:" >&2
                printf '%s\n' "$out" | sed 's/^/        /' >&2
                echo "      Something an open_in-only image reaches names the default" >&2
                echo "      backing, most likely an \`Executor\` Drop path." >&2
                ;;
            3)
                bad=1
                echo "  $label: FAIL — grep failed reading $f's symbols, so its executor backing is unchecked" >&2
                ;;
        esac
    done <<< "$arts"
    [ "$clean" -eq 0 ] || echo "  $label: executor backing — $clean C/C++ cross image(s) link only their own storage"
    return "$bad"
}

# Positive + negative control for `executor_backing_leak`, on symbol lines
# copied from real images: the C and C++ mps2-an385-freertos talkers, the
# nros-node static as rustc mangles it, and a Zephyr image's Kconfig symbol.
executor_backing_self_test() {
    local bad=0 rc
    local c_storage='20001590 b __nros_executor_storage'
    local cpp_storage='20001590 V _ZN6rclcpp4Node19GlobalStorageHolderILi0EE7storageE'
    local static='20002000 b _RNvNtNtCs7HKF7r5WETc_9nros_node8executor7backing16EXECUTOR_BACKING.llvm.17170519844929639434'
    local kconfig='ffffffff A CONFIG_NROS_EXECUTOR_BACKING_BYTES'
    expect_leak() {
        rc=0
        executor_backing_leak <<<"$2" >/dev/null || rc=$?
        if [ "$rc" -ne "$3" ]; then
            echo "self-test FAILED: executor_backing_leak on $1 returned $rc, want $3." >&2
            bad=1
        fi
    }
    expect_leak "a C image with only its own storage" "$c_storage" 0
    expect_leak "a C++ image with only its own storage" "$cpp_storage" 0
    expect_leak "a C image that also links the static" "$c_storage"$'\n'"$static" 1
    expect_leak "a C++ image that also links the static" "$cpp_storage"$'\n'"$static" 1
    expect_leak "a Zephyr C image (Kconfig symbol, no static)" "$c_storage"$'\n'"$kconfig" 0
    expect_leak "a Rust image (the static, no C/C++ storage)" "$static" 2
    [ "$bad" -eq 0 ] && echo "self-test OK: the executor-backing check fails a C/C++ image that links the static, passes one that does not, and ignores Zephyr's Kconfig symbol and Rust images."
    return "$bad"
}

# shellcheck source=scripts/build/cargo.sh
. "$repo_root/scripts/build/cargo.sh"
# The one resolver (issue 1850): $NROS_CLI, this checkout's build, PATH, store.
nros_bin() {
    local b
    b="$(nros_cli_bin 2>/dev/null)" || return 1
    printf '%s' "$b"
}

# shellcheck source=scripts/build/launch-resolve-stale.sh
. "$repo_root/scripts/build/launch-resolve-stale.sh"
# shellcheck source=scripts/build/launch-resolver-identity.sh
. "$repo_root/scripts/build/launch-resolver-identity.sh"

# ## Preconditions are asked ONCE, up front, and never read as a template defect
#
# Issue 1453 (2026-09-28): getting to the real `multi-package-workspace` error
# took three local runs, each stopped by a different missing tool — no
# `nros-launch-resolve`, then a stale in-tree CLI (a `play_launch` pin move is
# a CLI build input, issues 0409/1018) — and each was reported identically as
# "the copy does not build". On the merge queue that is worse than slow: a
# provisioning slip in the job would eject a batch with a verdict that blames
# the templates. So the tools every HOST project needs are checked before any
# copy is built, each with its own remedy, and a failure here says plainly that
# no template was examined.
#
# `preflight_judge` is the verdict, over facts gathered by
# `preflight_host_tools`; split so the self-test can drive every arm without
# un-building anything.
#
# preflight_judge <nros> <own-cli> <cli-stale-msg> <resolver> <built-resolver> <resolver-stale 0|1>
#   <nros>            the CLI the builds will run (empty: none)
#   <own-cli>         this checkout's own build of it (empty: none) — staleness
#                     is a question only about THAT binary; a store CLI has no
#                     source stamp to compare
#   <cli-stale-msg>   `nros source-stamp`'s refusal (empty: fresh)
#   <resolver>        the resolver `nros configure` will spawn (empty: none)
#   <built-resolver>  where this checkout's `setup-launch-resolve` writes it
#   <resolver-stale>  0 when `nros_launch_resolve_stale` says stale
preflight_judge() {
    local nros="$1" own="$2" cli_stale="$3" resolver="$4" built="$5" r_stale="$6"
    if [ -z "$nros" ]; then
        echo "check-template-copy-out: PRECONDITION — no \`nros\` CLI to build with." >&2
        echo "  Looked where nros_cli_bin looks: \$NROS_CLI, this checkout's build," >&2
        echo "  PATH, the store. Build it:  just setup-cli" >&2
        echo "  No template was built; this is not a finding about any of them." >&2
        return 1
    fi
    if [ -n "$own" ] && [ "$own" = "$nros" ] && [ -n "$cli_stale" ]; then
        echo "check-template-copy-out: PRECONDITION — the in-tree \`nros\` CLI is STALE:" >&2
        printf '%s\n' "$cli_stale" | sed 's/^/    /' >&2
        echo "  Rebuild it:  just setup-cli   (then just setup-launch-resolve — issue 1487)" >&2
        echo "  No template was built; this is not a finding about any of them." >&2
        return 1
    fi
    if [ -z "$resolver" ]; then
        echo "check-template-copy-out: PRECONDITION — no \`nros-launch-resolve\`." >&2
        echo "  \`nros configure\` spawns it to resolve every workspace template's bringup," >&2
        echo "  so without it every host copy fails at sync. Build it:" >&2
        echo "    just setup-launch-resolve" >&2
        echo "  No template was built; this is not a finding about any of them." >&2
        return 1
    fi
    if [ "$resolver" = "$built" ] && [ "$r_stale" = 0 ]; then
        echo "check-template-copy-out: PRECONDITION — \`nros-launch-resolve\` is STALE" >&2
        echo "  ($resolver no longer matches its sources; \`nros configure\` refuses a" >&2
        echo "   resolver from another layer-2 checkout — issue 0409). Rebuild it:" >&2
        echo "    just setup-launch-resolve" >&2
        echo "  No template was built; this is not a finding about any of them." >&2
        return 1
    fi
    return 0
}

# Gather the facts `preflight_judge` rules on, for THIS checkout.
preflight_host_tools() {
    local nros own cli_stale="" resolver built r_stale=1 out
    nros="$(nros_bin)" || nros=""
    own="$(NROS_CLI= nros_cli_bin --checkout-only 2>/dev/null)" || own=""
    if [ -n "$own" ] && [ "$own" = "$nros" ]; then
        if ! out="$("$nros" source-stamp 2>&1)"; then
            cli_stale="${out:-source-stamp refused with no message}"
        fi
    fi
    resolver="$(nros_launch_resolve_bin "$repo_root" 2>/dev/null)" || resolver=""
    built="$(nros_launch_resolve_built_bin "$repo_root")"
    if nros_launch_resolve_stale "$repo_root"; then r_stale=0; fi
    preflight_judge "$nros" "$own" "$cli_stale" "$resolver" "$built" "$r_stale"
}

# Every arm of `preflight_judge`, on synthetic facts — including the all-good
# row, so a judge that refuses everything fails here too.
preflight_self_test() {
    local bad=0 rc desc want
    _pf_case() {
        desc="$1"; want="$2"; shift 2
        rc=0
        preflight_judge "$@" 2>/dev/null || rc=$?
        if { [ "$want" = ok ] && [ "$rc" -ne 0 ]; } || { [ "$want" = refuse ] && [ "$rc" -eq 0 ]; }; then
            echo "self-test FAILED: preflight — $desc (expected $want, rc=$rc)." >&2
            bad=1
        fi
    }
    _pf_case "all tools present and fresh"    ok     /c/nros /c/nros ""      /c/lr /c/lr 1
    _pf_case "no CLI"                         refuse ""      ""      ""      /c/lr /c/lr 1
    _pf_case "stale in-tree CLI"              refuse /c/nros /c/nros "STALE" /c/lr /c/lr 1
    _pf_case "store CLI is not stamp-checked" ok     /s/nros /c/nros "STALE" /c/lr /c/lr 1
    _pf_case "no launch resolver"             refuse /c/nros /c/nros ""      ""    /c/lr 1
    _pf_case "stale launch resolver"          refuse /c/nros /c/nros ""      /c/lr /c/lr 0
    _pf_case "an explicit resolver elsewhere" ok     /c/nros /c/nros ""      /x/lr /c/lr 0
    unset -f _pf_case
    [ "$bad" -eq 0 ] || return 1
    echo "self-test OK: every preflight arm refuses a missing or stale tool, and passes fresh ones."
    return 0
}


# Build one copied-out HOST project with `nros configure` + `nros build`. Returns 0
# on success, 1 on a build failure, 3 when there is no `nros` to build with.
# Issue 2100, phase-543 W4 — where one copy's build cache lives: under its own
# scratch dir (the directory of its build log), on EVERY lane. It used to share
# the checkout's `corrosion-cargo` group unless the lane released its output,
# on the reasoning that one warm group serves them all. Measured, it served
# nothing: each copy's image crates land in per-leaf folders named by a hash
# that is new on every run (`nros-{c,cpp}-image_<hash>`, ~10 per `ci gate`, none
# read again), so the group grew 71 -> 135 G in one day of gate runs while every
# copy built cold anyway. The scratch path is stable and emptied when handed out,
# so the cache now costs one unit's tree and no more. `NROS_KEEP_CACHES=1`
# restores the shared cache, for diagnosing it.
#
# The caller declares `local -x NROS_BUILD_ROOT NROS_SIZES_PROBE_TARGET_DIR`;
# bash scoping is dynamic, so the assignments land in the caller's locals and
# reach only that copy's build. Set only when asked, because an exported empty
# value is a different environment. The sizes-probe dir is re-derived because
# scripts/build/cargo.sh exported it from the checkout's root when it was
# sourced; without that, every copy's probe still landed in the checkout.
copy_cache_vars() {
    NROS_BUILD_ROOT="$1/build-root"
    NROS_SIZES_PROBE_TARGET_DIR="$(nros_build_dir "$NROS_KIND_SIZES_PROBE")" || NROS_SIZES_PROBE_TARGET_DIR=""
    # An empty or relative value is not "no override": the probe resolves it
    # against the crate it builds and writes its cache INTO the source tree
    # (phase-543 W4 measured 1.1 G in `packages/api/nros-c/`). Refuse.
    case "$NROS_SIZES_PROBE_TARGET_DIR" in
        /*) ;;
        *) echo "check-template-copy-out: could not derive a copy's sizes-probe dir (got '$NROS_SIZES_PROBE_TARGET_DIR')" >&2
           exit 2 ;;
    esac
}

build_copy() {
    local ws="$1" log="$2" nros rc
    if [ "${NROS_KEEP_CACHES:-}" != 1 ]; then
        local -x NROS_BUILD_ROOT NROS_SIZES_PROBE_TARGET_DIR
        copy_cache_vars "$(dirname "$log")"
    fi
    nros="$(nros_bin)" || return 3
    [ -n "$nros" ] || return 3
    : > "$log"
    rc=0
    "$nros" configure "$ws" >> "$log" 2>&1 || rc=$?
    [ "$rc" -eq 0 ] || return 1
    rc=0
    "$nros" build --workspace "$ws" >> "$log" 2>&1 || rc=$?
    [ "$rc" -eq 0 ] || return 1
    return 0
}

# The road a CROSS project takes for <board>, printed as one word: `cargo` (a
# cargo leaf: a `Cargo.toml` and no `CMakeLists.txt`), `cmake` (the descriptor
# names `[board.cmake] toolchain_file`), `zephyr` (`[board.zephyr] west_board`,
# or a Zephyr platform) or `none`. In that order, so a board with both a
# toolchain file and a west board builds by CMake. ONE predicate: `build_cross`
# dispatches on it and `unit_part` splits the lane on it (issue 2219), so the
# split can never disagree with the road a unit actually takes.
cross_road() {
    local proj="$1" board_toml="$2" board="$3" platform="$4" helper v
    if [ -f "$proj/Cargo.toml" ] && [ ! -f "$proj/CMakeLists.txt" ]; then
        echo cargo; return 0
    fi
    helper="$repo_root/scripts/lib/template_projects.py"
    v="$(python3 "$helper" descriptor "$board_toml" "$board" cmake.toolchain_file)" || return 1
    if [ -n "$v" ]; then echo cmake; return 0; fi
    v="$(python3 "$helper" descriptor "$board_toml" "$board" zephyr.west_board)" || return 1
    if [ "$platform" = "zephyr" ] || [ -n "$v" ]; then echo zephyr; return 0; fi
    echo none
}

# The part (see "Parts" in the header) of one project of a template, from its
# tracked tree in place: `zephyr` when its boards take the Zephyr road,
# `no-zephyr` otherwise. A HOST project is `no-zephyr` whatever cross images it
# also declares, because this gate builds only its host images. Prints nothing
# and returns 1 when the board's facts cannot be read, and returns 2 for a
# project whose boards span both parts. Either way the caller refuses the run
# rather than guessing a side.
unit_part() {
    local tmpl="$1" proj="$2" pdir boards b nros facts rc road
    local board_toml platform line zephyr=0 other=0
    pdir="$repo_root/$templates_dir/$tmpl"
    [ "$proj" = "." ] || pdir="$pdir/$proj"
    boards="$(project_boards "$tmpl" "$proj")" || return 1
    case $'\n'"$boards"$'\n' in *$'\n'linux$'\n'*) echo no-zephyr; return 0 ;; esac
    nros="$(nros_bin)" || return 1
    [ -n "$nros" ] || return 1
    while IFS= read -r b; do
        [ -n "$b" ] || continue
        rc=0
        facts="$("$nros" dev image board-facts "$pdir" --board "$b" 2>/dev/null)" || rc=$?
        [ "$rc" -eq 0 ] || return 1
        board_toml=""; platform=""
        while IFS= read -r line; do
            case "$line" in
                NROS_BOARD_TOML=*) board_toml="${line#*=}" ;;
                NROS_PLATFORM_NAME=*) platform="${line#*=}" ;;
            esac
        done <<< "$facts"
        [ -n "$board_toml" ] || return 1
        road="$(cross_road "$pdir" "$board_toml" "$b" "$platform")" || return 1
        if [ "$road" = zephyr ]; then zephyr=1; else other=1; fi
    done <<< "$boards"
    if [ "$zephyr" -eq 1 ] && [ "$other" -eq 1 ]; then return 2; fi
    if [ "$zephyr" -eq 1 ]; then echo zephyr; else echo no-zephyr; fi
}

# Build one copied-out CROSS project for <board> by the road its descriptor
# declares (see the header). Returns 0 built, 1 failed, 3 no `nros`, and 4 when a
# precondition is absent — in which case the skip is already RECORDED in the
# ledger under <label> — or 5 for the same absence under
# NROS_CHECK_SKIP_STRICT=1, where it is a failure.
build_cross() {
    local proj="$1" board="$2" log="$3" label="$4" nros rc facts err
    if [ "${NROS_KEEP_CACHES:-}" != 1 ]; then
        local -x NROS_BUILD_ROOT NROS_SIZES_PROBE_TARGET_DIR
        copy_cache_vars "$(dirname "$log")"
    fi
    nros="$(nros_bin)" || return 3
    [ -n "$nros" ] || return 3
    : > "$log"

    # The board's facts, from the leaf's own system.toml. An SDK root the leaf
    # names through `{env:VAR}` with VAR unset is the CLI's refusal "… which is
    # not set" — that is the SDK being absent, not a template defect.
    err="$(mktemp)" || return 1
    rc=0
    facts="$("$nros" dev image board-facts "$proj" --board "$board" 2>"$err")" || rc=$?
    if [ "$rc" -ne 0 ]; then
        cat "$err" >> "$log"
        local unset_rc=0
        nros_grep_q 'which is not set' "$err" || unset_rc=$?
        case "$unset_rc" in
            0)
                local why
                why="$(sed -n '/which is not set/{s/^Error: //;s|^[^ ]*system.toml: ||;p;q;}' "$err")"
                rm -f "$err"
                nros_check_unverified "$gate" "$label ($board): SDK not provisioned — $why" || return 5
                return 4
                ;;
        esac
        rm -f "$err"
        return 1
    fi
    rm -f "$err"

    local board_toml="" platform="" line key val
    local -a sdk_missing=()
    while IFS= read -r line; do
        key="${line%%=*}"
        val="${line#*=}"
        case "$key" in
            NROS_BOARD_TOML) board_toml="$val" ;;
            NROS_PLATFORM_NAME) platform="$val" ;;
            NROS_SDK_*)
                # A root that exists but is EMPTY is an uninitialised submodule,
                # which is how a checkout without that SDK looks.
                if [ -z "$val" ] || [ ! -d "$val" ] || [ -z "$(ls -A "$val" 2>/dev/null)" ]; then
                    sdk_missing+=("${key#NROS_SDK_}=${val:-<empty>}")
                fi
                ;;
        esac
    done <<< "$facts"
    if [ "${#sdk_missing[@]}" -gt 0 ]; then
        nros_check_unverified "$gate" "$label ($board): SDK not provisioned — absent or empty: ${sdk_missing[*]}" || return 5
        return 4
    fi
    [ -n "$board_toml" ] || { echo "board-facts named no descriptor for '$board'" >> "$log"; return 1; }

    # A cargo LEAF (a `Cargo.toml` and no `CMakeLists.txt`, the shape
    # `nros new <name> --board <board>` writes for Rust — phase-525 W2) is built
    # the way its README says: `nros configure` + `nros build` in the leaf, which
    # takes the triple and the rest of the board's cargo settings from the
    # descriptor (RFC-0098 D1). A board whose toolchain is absent is the build's
    # own preflight refusal, which is a missing precondition, not a defect.
    if [ "$(cross_road "$proj" "$board_toml" "$board" "$platform")" = cargo ]; then
        rc=0
        (cd "$proj" && "$nros" configure) >> "$log" 2>&1 || rc=$?
        if [ "$rc" -eq 0 ]; then
            (cd "$proj" && "$nros" build) >> "$log" 2>&1 || rc=$?
        fi
        [ "$rc" -eq 0 ] && return 0
        local pre_rc=0
        nros_grep_q 'missing prerequisites for this build' "$log" || pre_rc=$?
        if [ "$pre_rc" -eq 0 ]; then
            local what
            what="$(sed -n 's/^  - //p' "$log" | paste -sd ';' -)"
            nros_check_unverified "$gate" "$label ($board): toolchain not provisioned — ${what:-see the preflight in the log} (nros setup $board)" || return 5
            return 4
        fi
        return 1
    fi

    local road toolchain
    road="$(cross_road "$proj" "$board_toml" "$board" "$platform")" || return 1

    if [ "$road" = cmake ]; then
        toolchain="$(python3 "$repo_root/scripts/lib/template_projects.py" descriptor "$board_toml" "$board" cmake.toolchain_file)" || return 1
        local tc="$repo_root/$toolchain" cc
        [ -f "$tc" ] || { echo "toolchain file $toolchain (from $board_toml) does not exist" >> "$log"; return 1; }
        cc="$(nros_cmake_toolchain_resolved_cc "$tc")"
        if [ -z "$cc" ] || ! command -v "$cc" >/dev/null 2>&1; then
            nros_check_unverified "$gate" "$label ($board): cross compiler not provisioned — $toolchain resolves none (nros setup $board)" || return 5
            return 4
        fi
        local -a gen=()
        command -v ninja >/dev/null 2>&1 && gen=(-G Ninja)
        rc=0
        # Issue 1925: the copy sits outside the checkout, so nothing but an
        # explicit root reaches `find_package(nano_ros)` — and an inherited one
        # names whichever checkout spawned this shell. The helper names THIS one.
        nros_copy_out_cmake_configure "${gen[@]}" -S "$proj" -B "$proj/build" -DCMAKE_TOOLCHAIN_FILE="$tc" >> "$log" 2>&1 || rc=$?
        [ "$rc" -eq 0 ] || return 1
        cmake --build "$proj/build" >> "$log" 2>&1 || return 1
        return 0
    fi

    if [ "$road" = zephyr ]; then
        # Issue 2219: the `no-zephyr` part runs on runners with no west
        # workspace, so a Zephyr unit there would only ever be NOT VERIFIED.
        # Reaching this arm in that part means the split put a Zephyr unit on
        # the wrong side, which is a defect of the split, not a missing SDK.
        if [ "$part" = no-zephyr ]; then
            echo "  $label ($board): takes the Zephyr road, but this run is \`--part no-zephyr\`," >> "$log"
            echo "  whose runners have no west workspace. Teach the part split (cross_road /" >> "$log"
            echo "  unit_part in scripts/check-template-copy-out.sh) about this unit." >> "$log"
            return 1
        fi
        local zws=""
        zws="$(bash "$repo_root/scripts/lib/zephyr-workspace.sh" --absolute resolve 2>/dev/null)" || zws=""
        if [ -z "$zws" ] || [ ! -d "$zws/zephyr" ]; then
            nros_check_unverified "$gate" "$label ($board): Zephyr not provisioned — no west workspace resolves (just zephyr setup)" || return 5
            return 4
        fi
        # A known defect of ONE template, named by its issue, is a NOT VERIFIED
        # with that reason -- never a pass, and never a blanket skip of the
        # road (which is what hid issue 2140 behind 1782).
        local known="${KNOWN_UNBUILDABLE[$label]:-}"
        if [ -n "$known" ]; then
            nros_check_unverified "$gate" "$label ($board): $known" || return 5
            return 4
        fi
        # Issue 1782: the leaf names its board package (`mps2-an385-zephyr`),
        # which lowers to the west board AND carries the board's Kconfig, and
        # its image's `os_config` names the rest. So the road is the one a user
        # runs: `nros configure` + `nros build` in the leaf, against the resolved
        # west workspace.
        rc=0
        (cd "$proj" && "$nros" configure) >> "$log" 2>&1 || rc=$?
        [ "$rc" -eq 0 ] || return 1
        (cd "$proj" && "$nros" build --zephyr-workspace "$zws") >> "$log" 2>&1 || rc=$?
        [ "$rc" -eq 0 ] || return 1
        return 0
    fi

    echo "board '$board' ($board_toml) declares neither [board.cmake] toolchain_file nor [board.zephyr] west_board," >> "$log"
    echo "so this gate has no road for it. Teach scripts/check-template-copy-out.sh one." >> "$log"
    return 1
}

# Report a failed build with the TAIL of its log.
#
# The TAIL, not the head. This printed `sed -n '1,12p'` until issue 1453's
# 2026-09-28 section: the first lines of a copy's build are `nros configure`'s
# progress (`sync: codegen std_msgs`, `sync: resolved …`), so the twelve lines
# shown were always preamble and the error — which cargo, cmake and the CLI's
# own refusals all put LAST — was never among them. Two CI runs reported this
# template as failing with no visible reason, and the reason was in the log the
# whole time, below the cut.
report_build_failure() {
    local label="$1" log="$2"
    echo "  $label: FAIL — the copy does not build" >&2
    if [ -s "$log" ]; then
        echo "      last 40 line(s) of the copy's build log:" >&2
        tail -n 40 "$log" | sed 's/^/      /' >&2
        echo "      full log: $log" >&2
    fi
}

# The verdict on a run's count: fails (and says why) when <in-scope> units were
# asked for and <verified> of them is 0. A run with nothing in scope (a shard or
# part that owns no unit) is not this; it has nothing to verify.
built_nothing_verdict() {
    local in_scope="$1" verified="$2"
    if [ "$in_scope" -gt 0 ] && [ "$verified" -eq 0 ]; then
        echo "check-template-copy-out: no project was BUILT — all $in_scope in scope are NOT VERIFIED (see above)." >&2
        echo "  A lane that built nothing has verified nothing; that is not a pass." >&2
        return 1
    fi
    return 0
}

# Build one PROJECT of a template from a copy of the WHOLE template. Returns 0
# OK, 1 FAIL, 2 no `nros` CLI, 4 not verified (recorded in the ledger), 6 a
# precondition absent under NROS_CHECK_SKIP_STRICT=1.
run_one() {
    local tmpl="$1" proj="$2" label work dest log arts n
    label="$(project_label "$tmpl" "$proj")"
    nros_gate_scratch work template-copy-out || return 3
    dest="$work/copy"
    log="$work/build.log"
    if ! copy_out "$tmpl" "$dest"; then
        echo "  $label: FAIL — could not copy the tracked file set out" >&2
        rm -rf "$work"
        return 1
    fi
    local ws="$dest/$templates_dir/$tmpl" pdir boards b
    if [ "$proj" = "." ]; then pdir="$ws"; else pdir="$ws/$proj"; fi
    boards="$(project_boards "$tmpl" "$proj")" || { echo "  $label: FAIL — could not read its images" >&2; nros_gate_scratch_failed "$work"; return 1; }

    local brc=0 host=0 cross=()
    while IFS= read -r b; do
        [ -n "$b" ] || continue
        if [ "$b" = "linux" ]; then host=1; else cross+=("$b"); fi
    done <<< "$boards"

    if [ "$host" -eq 1 ]; then
        # A workspace's cross images are built by that platform's own lane;
        # this lane builds what `nros build` builds on the host. Recorded, not
        # dropped, so the closing line still says they went unverified here.
        # The host build runs FIRST and whatever the cross images are: #7208
        # -- recording one used to skip it, so a template that added a cross
        # image silently lost its host check as well.
        build_copy "$pdir" "$log" || brc=$?
        if [ "$brc" -eq 0 ]; then
            for b in "${cross[@]}"; do
                nros_check_unverified "$gate" "$label ($b): a cross image in a host workspace is not built by this lane" || brc=5
            done
        fi
    else
        local one any_built=0 any_skipped=0
        for b in "${cross[@]}"; do
            one=0
            build_cross "$pdir" "$b" "$log" "$label" || one=$?
            case "$one" in
                0) any_built=1 ;;
                4) any_skipped=1 ;;
                *) brc="$one"; break ;;
            esac
        done
        if [ "$brc" -eq 0 ] && [ "$any_built" -eq 0 ] && [ "$any_skipped" -eq 1 ]; then
            echo "  $label: NOT VERIFIED — see [SKIPPED] above"
            rm -rf "$work"
            return 4
        fi
    fi

    if [ "$brc" -eq 3 ]; then
        # NOT a template failure, and saying so matters: in a pristine worktree
        # this arm is the whole verdict, and the first spelling reported
        # "the copy does not build" over a `sed: can't read .../build.log`,
        # which blames the template for a missing tool.
        echo "  $label: FAIL — no \`nros\` CLI to build with" >&2
        echo "      Looked where nros_cli_bin looks: \$NROS_CLI, this checkout's" >&2
        echo "      build, PATH, the store. Build it: just setup-cli" >&2
        return 2
    fi
    if [ "$brc" -eq 5 ]; then
        echo "  $label: FAIL — a precondition is absent and NROS_CHECK_SKIP_STRICT=1 (see [FAIL] above)" >&2
        rm -rf "$work"
        return 6
    fi
    if [ "$brc" -ne 0 ]; then
        report_build_failure "$label" "$log"
        nros_gate_scratch_failed "$work"
        return 1
    fi
    arts="$(built_artifacts "$pdir")"
    n="$(printf '%s' "$arts" | grep -c . )"
    if [ "$n" -eq 0 ]; then
        echo "  $label: FAIL — build exited 0 but produced no executable" >&2
        echo "      (rc=0 with an empty artifact set is the vacuous pass this" >&2
        echo "       predicate exists to catch; full log: $log)" >&2
        nros_gate_scratch_failed "$work"
        return 1
    fi
    if ! check_executor_backing "$label" "$arts"; then
        nros_gate_scratch_failed "$work"
        return 1
    fi
    echo "  $label: OK — $n artifact(s), e.g. ${arts%%$'\n'*}" | sed "s|$pdir/||"
    rm -rf "$work"
    return 0
}

# ## The workspace `nros new` writes (phase-531 W4, RFC-0121 D4)
#
# The first chapter does not copy a template, it scaffolds one: `nros new
# <ws> --board <board> --template talker`. That workspace is the copy-out a
# reader gets, so it is built here as a reader builds it, `nros configure` +
# `nros build` at its root, scaffolded into a scratch dir outside the checkout.
#
# The boards are the first chapter's: the host, and the QEMU board RFC-0116
# measures the field budget on. A board is added here when a getting-started
# chapter starts from `nros new --board` for it.
#
# `runner-package` is not a board: it is the runner package `nros new <name>
# --kind runner` writes (phase-527 W7, RFC-0119 D10), scaffolded into a copy of
# `multi-node-workspace` and selected for its `linux` image. It rides in this
# list so the part/shard plumbing places it like any scaffold (`no-zephyr`);
# `run_scaffold` hands it to `run_runner_package`.
SCAFFOLD_BOARDS=(linux mps2-an385-baremetal runner-package)

# What RFC-0121 D4 promises the workspace holds, one line per violation: a
# library node package and a bringup of `package.xml` + `system.toml` +
# `system.contract.yaml` only (no `launch/`, which is generated; the contract
# is D4's 2026-11-06 amendment), one `[image.*]`, and no root build file
# or `system.toml` beside code. Asked of the freshly scaffolded tree, before
# any build writes into it.
scaffold_shape_violations() {
    # Two statements: `local`'s words are all expanded before any is assigned.
    local ws="$1" f n
    local node="$ws/src/sensor_node" bringup="$ws/src/sensor_node_bringup"
    for f in Cargo.toml CMakeLists.txt system.toml; do
        [ -e "$ws/$f" ] && echo "a $f at the workspace root"
    done
    [ -f "$node/package.xml" ] || echo "no node package at src/sensor_node"
    [ -e "$node/system.toml" ] && echo "a system.toml beside the node's code"
    [ -e "$node/src/main.rs" ] && echo "a main.rs in the node package (a node package is a library)"
    [ -e "$bringup/launch" ] && echo "a launch/ in the bringup (its launch file is generated)"
    n="$(ls -A "$bringup" 2>/dev/null | grep -v -x -e package.xml -e system.toml -e system.contract.yaml | wc -l)"
    [ "$n" -eq 0 ] || echo "$n file(s) in the bringup beyond package.xml, system.toml and system.contract.yaml"
    n="$(grep -c '^\[image\.[^].]*\]' "$bringup/system.toml" 2>/dev/null)" || n=0
    [ "$n" -eq 1 ] || echo "$n [image.*] tables in the bringup's system.toml (one is the promise)"
    return 0
}

# phase-527 W7 acceptance: a scaffolded runner, copied out of the tree, builds
# in a fresh workspace, passes `nros check` (issue 2294), and runs the native
# talker through `method = "<its name>"` at the image level. The workspace is
# a copy of `multi-node-workspace` (tracked files, worktree content), the
# runner is written by `nros new acme_runner --kind runner` inside it, and the
# run must show both the runner's own line and the talker's output. Returns as
# `run_one` does.
run_runner_package() {
    local label="nros new acme_runner --kind runner" work ws log nros rc out
    nros="$(nros_bin)" || nros=""
    if [ -z "$nros" ]; then
        echo "  $label: FAIL — no \`nros\` CLI to build with (just setup-cli)" >&2
        return 2
    fi
    nros_gate_scratch work template-copy-out || return 3
    log="$work/build.log"
    ws="$work/ws"
    copy_out multi-node-workspace "$work/copy" || { echo "  $label: FAIL — could not copy multi-node-workspace" >&2; return 1; }
    mv "$work/copy/$templates_dir/multi-node-workspace" "$ws" || return 1
    rc=0
    (cd "$ws" && "$nros" new acme_runner --kind runner) > "$log" 2>&1 || rc=$?
    if [ "$rc" -ne 0 ] || [ ! -f "$ws/src/acme_runner/nros-runner.toml" ]; then
        echo "  $label: FAIL — the scaffold wrote no src/acme_runner/ (full log: $log)" >&2
        nros_gate_scratch_failed "$work"
        return 1
    fi
    printf '\n[image.linux.run]\nmethod = "acme_runner"\n' >> "$ws/src/demo_bringup/system.toml"
    if [ "${NROS_KEEP_CACHES:-}" != 1 ]; then
        local -x NROS_BUILD_ROOT NROS_SIZES_PROBE_TARGET_DIR
        copy_cache_vars "$work"
    fi
    { (cd "$ws" && "$nros" configure) && (cd "$ws" && "$nros" build) \
        && (cd "$ws" && "$nros" check acme_runner --no-build); } >> "$log" 2>&1 || rc=$?
    if [ "$rc" -ne 0 ]; then
        report_build_failure "$label" "$log"
        nros_gate_scratch_failed "$work"
        return 1
    fi
    rc=0
    out="$(cd "$ws" && "${NROS_DEADLINE[@]}" 300 "$nros" run --expect 'Publishing' --timeout 120 2>&1)" || rc=$?
    printf '%s\n' "$out" >> "$log"
    if [ "$rc" -ne 0 ] || ! nros_grep_q "acme_runner: running" <<<"$out"; then
        echo "  $label: FAIL — \`nros run\` did not reach the talker through acme_runner (rc=$rc; full log: $log)" >&2
        nros_gate_scratch_failed "$work"
        return 1
    fi
    echo "  $label: OK — built, \`nros check\` passed, the talker ran through it"
    rm -rf "$work"
    return 0
}

# Scaffold one workspace for <board> and build it. Returns as `run_one` does.
run_scaffold() {
    # Two statements: `local`'s words are all expanded before any is assigned.
    local board="$1"
    if [ "$board" = runner-package ]; then
        run_runner_package
        return
    fi
    local label="nros new --board $board" work pdir log nros rc v
    nros="$(nros_bin)" || nros=""
    if [ -z "$nros" ]; then
        echo "  $label: FAIL — no \`nros\` CLI to build with (just setup-cli)" >&2
        return 2
    fi
    nros_gate_scratch work template-copy-out || return 3
    log="$work/build.log"
    pdir="$work/sensor_ws"
    rc=0
    (cd "$work" && "$nros" new sensor_ws --board "$board" --template talker) > "$log" 2>&1 || rc=$?
    if [ "$rc" -ne 0 ]; then
        report_build_failure "$label" "$log"
        nros_gate_scratch_failed "$work"
        return 1
    fi
    v="$(scaffold_shape_violations "$pdir")"
    if [ -n "$v" ]; then
        echo "  $label: FAIL — the scaffold is not the RFC-0121 D4 workspace:" >&2
        printf '%s\n' "$v" | sed 's/^/      - /' >&2
        nros_gate_scratch_failed "$work"
        return 1
    fi
    if [ "${NROS_KEEP_CACHES:-}" != 1 ]; then
        local -x NROS_BUILD_ROOT NROS_SIZES_PROBE_TARGET_DIR
        copy_cache_vars "$work"
    fi
    (cd "$pdir" && "$nros" configure) >> "$log" 2>&1 || rc=$?
    [ "$rc" -eq 0 ] && { (cd "$pdir" && "$nros" build) >> "$log" 2>&1 || rc=$?; }
    if [ "$rc" -ne 0 ] && [ "$board" != linux ]; then
        # A board whose toolchain is absent is the build's own preflight
        # refusal: a missing precondition, not a defect of the scaffold.
        local pre_rc=0 what
        nros_grep_q 'missing prerequisites for this build' "$log" || pre_rc=$?
        if [ "$pre_rc" -eq 0 ]; then
            what="$(sed -n 's/^  - //p' "$log" | paste -sd ';' -)"
            nros_check_unverified "$gate" "$label ($board): toolchain not provisioned — ${what:-see the preflight in the log} (nros setup $board)" || { rm -rf "$work"; return 6; }
            echo "  $label: NOT VERIFIED — see [SKIPPED] above"
            rm -rf "$work"
            return 4
        fi
    fi
    if [ "$rc" -ne 0 ]; then
        report_build_failure "$label" "$log"
        nros_gate_scratch_failed "$work"
        return 1
    fi
    local arts n
    arts="$(built_artifacts "$pdir")"
    n="$(printf '%s' "$arts" | grep -c . )"
    if [ "$n" -eq 0 ]; then
        echo "  $label: FAIL — build exited 0 but produced no executable (full log: $log)" >&2
        nros_gate_scratch_failed "$work"
        return 1
    fi
    if ! check_executor_backing "$label" "$arts"; then
        nros_gate_scratch_failed "$work"
        return 1
    fi
    echo "  $label: OK — $n artifact(s), e.g. ${arts%%$'\n'*}" | sed "s|$pdir/||"
    rm -rf "$work"
    return 0
}

# Issue 2219's two controls. The verdict: a run with units in scope that built
# none of them fails, and a run with nothing in scope (a shard owning no unit)
# does not. The split: one known project per side lands in that side, so the
# predicate `--part` filters on is seen to answer both ways. Placement needs the
# CLI's board facts but no SDK or west workspace, so it runs on any lane that
# runs this self-test.
part_self_test() {
    local bad=0 got want entry
    built_nothing_verdict 5 0 2>/dev/null && { echo "self-test FAILED: a run that built 0 of 5 in-scope units passed." >&2; bad=1; }
    built_nothing_verdict 1 0 2>/dev/null && { echo "self-test FAILED: a run that built 0 of 1 in-scope unit passed." >&2; bad=1; }
    built_nothing_verdict 0 0 2>/dev/null || { echo "self-test FAILED: a run with no unit in scope failed." >&2; bad=1; }
    built_nothing_verdict 5 1 2>/dev/null || { echo "self-test FAILED: a run that built 1 of 5 units failed." >&2; bad=1; }
    for entry in "zephyr-byo app zephyr" "rclcpp-compat-smoke zephyr zephyr" \
                 "rclcpp-compat-smoke mps2-an385-freertos no-zephyr" "multi-node-workspace . no-zephyr"; do
        read -r t pr want <<< "$entry"
        got="$(unit_part "$t" "$pr")" || got="<error rc=$?>"
        if [ "$got" != "$want" ]; then
            echo "self-test FAILED: unit_part $t/$pr is '$got', expected '$want'." >&2
            bad=1
        fi
    done
    [ "$bad" -eq 0 ] || return 1
    echo "self-test OK: a run that built nothing in scope fails, and --part places a Zephyr and a non-Zephyr unit on their sides."
}

# The shape predicate's controls: a clean scaffolded workspace passes, and
# each thing RFC-0121 D4 forbids, planted alone, is reported.
scaffold_shape_self_test() {
    local work bad=0 v
    nros_gate_scratch work template-selftest || return 2
    _plant() {
        rm -rf "$work/p"
        mkdir -p "$work/p/src/sensor_node/src" "$work/p/src/sensor_node_bringup"
        : > "$work/p/src/sensor_node/package.xml"
        : > "$work/p/src/sensor_node/src/lib.rs"
        : > "$work/p/src/sensor_node_bringup/package.xml"
        printf '[system]\nname = "p"\n\n[image.linux]\nboard = "linux"\n' \
            > "$work/p/src/sensor_node_bringup/system.toml"
        : > "$work/p/src/sensor_node_bringup/system.contract.yaml"
    }
    _plant
    v="$(scaffold_shape_violations "$work/p")"
    [ -z "$v" ] || { echo "self-test FAILED: a clean scaffolded workspace reported: $v" >&2; bad=1; }
    local case_
    for case_ in root-cargo leaf-system main launch extra two-images no-node; do
        _plant
        case "$case_" in
            root-cargo) : > "$work/p/Cargo.toml" ;;
            leaf-system) : > "$work/p/src/sensor_node/system.toml" ;;
            main) : > "$work/p/src/sensor_node/src/main.rs" ;;
            launch) mkdir "$work/p/src/sensor_node_bringup/launch" ;;
            extra) : > "$work/p/src/sensor_node_bringup/CMakeLists.txt" ;;
            two-images) printf '\n[image.other]\nboard = "linux"\n' >> "$work/p/src/sensor_node_bringup/system.toml" ;;
            no-node) rm -rf "$work/p/src/sensor_node" ;;
        esac
        v="$(scaffold_shape_violations "$work/p")"
        [ -n "$v" ] || { echo "self-test FAILED: a scaffold with a planted $case_ passed the shape check" >&2; bad=1; }
    done
    unset -f _plant
    rm -rf "$work"
    [ "$bad" -eq 0 ] || return 1
    echo "self-test OK: the workspace shape check passes a clean scaffold and catches each planted violation."
    return 0
}

# Positive + negative control for `is_elf`, which no build-stage control reaches.
classifier_self_test() {
    local bin
    bin="$(command -v bash)"
    if ! is_elf "$bin"; then
        echo "self-test FAILED: is_elf says $bin is not an ELF." >&2
        echo "  The artifact predicate cannot succeed, so every template would" >&2
        echo "  be reported as having built nothing." >&2
        return 1
    fi
    if is_elf "${BASH_SOURCE[0]}"; then
        echo "self-test FAILED: is_elf says this shell script IS an ELF." >&2
        return 1
    fi
    echo "self-test OK: is_elf accepts an ELF and rejects a script."
    return 0
}

# Issue 1764's own control: the PROJECT rule. Every sub-project leaf must be its
# own project and every `src/` bringup must belong to the root — asked of the
# helper on synthetic paths (it needs no SDK), then of the real tree: a
# template whose root declares no image must not be reported as a root project.
projects_self_test() {
    python3 "$repo_root/scripts/lib/template_projects.py" --self-test || return 1
    local tmpl projs rc
    for tmpl in $(discover_templates); do
        rc=0
        projs="$(template_projects "$tmpl")" || rc=$?
        [ "$rc" -eq 0 ] || continue
        local src_manifests root_rc=0
        src_manifests="$(git ls-files "$templates_dir/$tmpl/src")"
        nros_grep_q -x '\.' <<<"$projs" || root_rc=$?
        [ "$root_rc" -le 1 ] || return 1
        if [ ! -f "$templates_dir/$tmpl/system.toml" ] \
            && [[ "$src_manifests" != *"/system.toml"* ]] \
            && [ "$root_rc" -eq 0 ]; then
            echo "self-test FAILED: $tmpl has no root or src/ system.toml, yet its ROOT is a project." >&2
            echo "  That is issue 1764: \`nros build\` at that root finds no [image.*]." >&2
            return 1
        fi
    done
    echo "self-test OK: projects are where their system.toml says (no root project without a root image)."
    return 0
}

self_test() {
    # Negative control. Break a copy the way the real defect did — a <depend>
    # that resolves to nothing — and require a FAIL. Uses the first template
    # with a HOST root project and a package.xml, so it cannot be outlived by a
    # rename.
    local tmpl work dest ws pkg rel rc
    # The package.xml comes from the INDEX, not from a walk of the copy: it is
    # a tracked file, and `check-no-tracked-file-find` is right that `find` is
    # the wrong instrument for one (7m36s -> 0.8s over the same paths). The
    # copy mirrors repo-relative paths, so the index path maps straight in.
    rel=""
    for tmpl in $(discover_templates); do
        local root_boards native_rc=0
        root_boards="$(project_boards "$tmpl" "." 2>/dev/null)"
        nros_grep_q -x linux <<<"$root_boards" || native_rc=$?
        [ "$native_rc" -le 1 ] || return 2
        [ "$native_rc" -eq 0 ] || continue
        rel="$(git ls-files "$templates_dir/$tmpl" | sed -n '/\/package\.xml$/{p;q;}')"
        [ -n "$rel" ] || continue
        break
    done
    [ -n "${tmpl:-}" ] && [ -n "$rel" ] || {
        echo "self-test: no buildable template with a package.xml to break" >&2
        return 2
    }

    nros_gate_scratch work template-selftest || return 2
    dest="$work/copy"
    copy_out "$tmpl" "$dest" || { echo "self-test: copy failed" >&2; return 2; }
    ws="$dest/$templates_dir/$tmpl"
    pkg="$dest/$rel"
    # `nano-ros` is the exact name that resolved to nothing; a hyphen also makes
    # it an illegal ROS package name, so no future rung can rescue it.
    sed -i 's|</package>|  <depend>nano-ros</depend>\n</package>|' "$pkg"

    rc=0
    build_copy "$ws" "$work/build.log" || rc=$?
    # A failure only counts when it is the one we caused (the cross control's
    # rule, below). Without this the control passed VACUOUSLY on a host with no
    # launch resolver: `nros configure` died on the missing tool before it ever read
    # the broken <depend> (issue 1453).
    local ours_rc=0
    # The refusal's line, wherever it is printed: rendered on its own line by
    # `nros build`, or folded into `nros configure`'s one-line `not configured`
    # report, which since issue 3087 is where the copy now stops.
    nros_grep_q -E '(^ +| )nano-ros — declared by' "$work/build.log" || ours_rc=$?
    if [ "$rc" -ne 0 ] && [ "$ours_rc" -ne 0 ]; then
        echo "self-test FAILED: the broken copy of $tmpl failed, but not on the injected <depend>." >&2
        echo "  The control cannot tell this arm's verdict from an unrelated breakage. Log tail:" >&2
        tail -n 20 "$work/build.log" | sed 's/^/      /' >&2
        rm -rf "$work"
        return 1
    fi
    rm -rf "$work"
    if [ "$rc" -eq 0 ]; then
        echo "self-test FAILED: a template with an unresolvable <depend> BUILT." >&2
        echo "  This checker cannot fail, so its green says nothing." >&2
        return 1
    fi
    echo "self-test OK: an unresolvable <depend> is caught (broke $tmpl)."
    return 0
}

# The cross arm's negative control: a sub-project whose copy cannot compile must
# be a FAIL. Breaks the first CMake sub-project it finds by naming a source
# that does not exist. Where that sub-project's SDK is absent the control
# cannot run, and it says so through the ledger rather than passing.
cross_self_test() {
    local tmpl proj b work dest pdir rc label
    for tmpl in $(discover_templates); do
        while IFS= read -r proj; do
            [ "$proj" != "." ] || continue
            b="$(project_boards "$tmpl" "$proj" | grep -vx linux | head -n1)"
            [ -n "$b" ] && [ -f "$templates_dir/$tmpl/$proj/CMakeLists.txt" ] || continue
            label="$(project_label "$tmpl" "$proj")"
            nros_gate_scratch work template-selftest || return 2
            dest="$work/copy"
            copy_out "$tmpl" "$dest" || { echo "self-test: copy failed" >&2; rm -rf "$work"; return 2; }
            pdir="$dest/$templates_dir/$tmpl/$proj"
            printf '\nadd_executable(nros_copy_out_selftest nros_copy_out_selftest_missing.cpp)\n' \
                >> "$pdir/CMakeLists.txt"
            rc=0
            build_cross "$pdir" "$b" "$work/build.log" "$label [self-test]" || rc=$?
            # A failure only counts when it is the one we caused: a copy that
            # fails for some OTHER reason would pass this control while saying
            # nothing about whether the arm can see a broken sub-project.
            local ours=0 ours_rc=0
            nros_grep_q 'nros_copy_out_selftest_missing' "$work/build.log" || ours_rc=$?
            [ "$ours_rc" -eq 0 ] && ours=1
            rm -rf "$work"
            case "$rc" in
                0)
                    echo "self-test FAILED: $label built with a missing source — the cross arm cannot fail." >&2
                    return 1 ;;
                4)
                    echo "self-test: cross arm NOT VERIFIED here ($label's preconditions are absent; recorded above)."
                    return 0 ;;
                5)
                    return 1 ;;
                *)
                    if [ "$ours" -ne 1 ]; then
                        echo "self-test FAILED: $label failed, but not on the injected missing source." >&2
                        echo "  The control cannot tell this arm's verdict from an unrelated breakage." >&2
                        return 1
                    fi
                    echo "self-test OK: a broken cross sub-project is caught (broke $label)."
                    return 0 ;;
            esac
        done < <(template_projects "$tmpl" 2>/dev/null)
    done
    echo "self-test FAILED: no template has a CMake cross sub-project for the cross arm's control." >&2
    return 1
}

mode="run"
shard=""
preload_last=""
part=""
case "${1:-}" in
    --list) mode="list"; shift ;;
    --self-test) mode="self-test"; shift ;;
esac
if [ "$mode" = run ]; then
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --part)
                part="${2:-}"
                case "$part" in
                    zephyr|no-zephyr) ;;
                    *) echo "check-template-copy-out: --part needs zephyr or no-zephyr" >&2; exit 2 ;;
                esac
                shift 2
                ;;
            --shard)
                shard="${2:-}"
                [ -n "$shard" ] || { echo "check-template-copy-out: --shard needs <k>/<n>" >&2; exit 2; }
                shift 2
                ;;
            --preload-last)
                preload_last="${2:-}"
                [ -n "$preload_last" ] || { echo "check-template-copy-out: --preload-last needs a unit" >&2; exit 2; }
                shift 2
                ;;
            *) break ;;
        esac
    done
    if [ -n "$preload_last" ] && [ -z "$shard" ]; then
        echo "check-template-copy-out: --preload-last only balances a --shard run" >&2
        exit 2
    fi
    if { [ -n "$shard" ] || [ -n "$part" ]; } && [ "$#" -gt 0 ]; then
        echo "check-template-copy-out: --shard and --part take no template names" >&2
        exit 2
    fi
fi

# Issue 2239: every scratch tree below is owned by this run, removed on the way
# out unless it is kept as failure evidence, and an earlier run's leftovers of
# the same scope are retired here.
nros_gate_scratch_init "$gate" "$mode part=$part shard=$shard $*"

if [ "$mode" = "self-test" ]; then
    rc=0
    classifier_self_test || rc=1
    executor_backing_self_test || rc=1
    projects_self_test || rc=1
    preflight_self_test || rc=1
    scaffold_shape_self_test || rc=1
    part_self_test || rc=1
    # The host control BUILDS a copy, so it needs the host tools too: a missing
    # one is a precondition, never a pass or a fail of the control.
    if preflight_host_tools; then
        self_test || rc=1
    else
        rc=1
    fi
    cross_self_test || rc=1
    exit "$rc"
fi

wanted=("$@")
buildable=()
skipped=()
for tmpl in $(discover_templates); do
    if [ "${#wanted[@]}" -gt 0 ]; then
        # No pipeline here (issue 1077): a matcher that exits early can kill
        # the writer with SIGPIPE, and under `pipefail` a MATCH then reads as
        # a MISS — which would silently drop the template the caller asked for.
        want_hit=0
        for w in "${wanted[@]}"; do
            [ "$w" = "$tmpl" ] && { want_hit=1; break; }
        done
        [ "$want_hit" -eq 1 ] || continue
    fi
    rc=0
    projs="$(template_projects "$tmpl")" || rc=$?
    case "$rc" in
        0)
            while IFS= read -r proj; do
                buildable+=("$tmpl"$'\t'"$proj")
            done <<< "$projs"
            ;;
        1) skipped+=("$tmpl") ;;
        *)
            echo "check-template-copy-out: could not read $tmpl's images" >&2
            exit 1
            ;;
    esac
done

if [ "$mode" = "list" ]; then
    echo "projects (a tracked system.toml declares an [image.*]):"
    for entry in "${buildable[@]}"; do
        tmpl="${entry%%$'\t'*}"
        proj="${entry#*$'\t'}"
        printf '  %s  [%s]\n' "$(project_label "$tmpl" "$proj")" \
            "$(project_boards "$tmpl" "$proj" | paste -sd, -)"
    done
    echo "skipped (no [image.*] — nothing for \`nros build\` to build):"
    printf '  %s\n' "${skipped[@]}"
    echo "scaffolded workspaces (\`nros new sensor_ws --board <b> --template talker\`):"
    printf '  %s\n' "${SCAFFOLD_BOARDS[@]}"
    exit 0
fi

if [ "${#buildable[@]}" -eq 0 ] && [ "${#wanted[@]}" -eq 0 ]; then
    echo "check-template-copy-out: no template declares an [image.*]." >&2
    echo "  That is not a pass — every copy-out template used to declare one," >&2
    echo "  so an empty set means discovery broke, not that the work is done." >&2
    exit 1
fi

scaffold_boards=("${SCAFFOLD_BOARDS[@]}")
# Every run owns the self-test unless a split gives it away: an unsplit run
# runs it first, here (GitHub #7181 -- it was the recipe's own first step, a
# second invocation), and a shard, a part or a harness unit keeps it only when
# it owns `@self-test` (below).
# It builds a host copy and a CMake cross copy, so it belongs to `no-zephyr`.
self_test_unit=1
# phase-543 W2 — the nextest harness runs this gate ONE UNIT PER TEST. A unit
# is what a shard already owns: `@self-test`, a project label, or
# `scaffold:<board>`. `NROS_GATE_LIST_UNITS=1` prints them, one per line, and
# exits; `NROS_GATE_UNIT=<unit>` runs that unit alone, through the same
# ownership filter a shard uses. An unknown unit is an error, never an empty
# pass.
if [ "${NROS_GATE_LIST_UNITS:-}" = 1 ] || [ -n "${NROS_GATE_UNIT:-}" ]; then
    all_units="$(
        echo "@self-test"
        for entry in "${buildable[@]}"; do
            project_label "${entry%%$'\t'*}" "${entry#*$'\t'}"
            echo
        done
        for b in "${scaffold_boards[@]}"; do echo "scaffold:$b"; done
    )"
    if [ "${NROS_GATE_LIST_UNITS:-}" = 1 ]; then
        # A unit on the Zephyr road needs a west workspace, beyond what the
        # gate as a whole needs (phase-543 W3): `<unit>\tneeds:zephyr`. The
        # road comes from `unit_part`, the split the CI parts already use; a
        # project it cannot place is a listing failure, never a guess.
        echo "@self-test"
        for entry in "${buildable[@]}"; do
            label="$(project_label "${entry%%$'\t'*}" "${entry#*$'\t'}")"
            rc=0
            up="$(unit_part "${entry%%$'\t'*}" "${entry#*$'\t'}")" || rc=$?
            if [ "$rc" -ne 0 ]; then
                echo "check-template-copy-out: cannot place $label on a road (unit_part rc=$rc)" >&2
                exit 2
            fi
            if [ "$up" = zephyr ]; then
                printf '%s\tneeds:zephyr\n' "$label"
                continue
            fi
            # Issue 2413 — a unit whose board builds with the pinned
            # arm-none-eabi-gcc needs it (`needs:arm-gcc`): the C++ templates
            # refuse the distro 10.3 below GCC 11 (issue 1936). Derived from
            # the board's own `[board.<b>] packages` row in the index, the
            # list `nros setup <board>` provisions, so no unit is named here.
            rc=0
            ub="$(project_boards "${entry%%$'\t'*}" "${entry#*$'\t'}")" || rc=$?
            if [ "$rc" -ne 0 ]; then
                echo "check-template-copy-out: cannot read $label's boards (rc=$rc)" >&2
                exit 2
            fi
            need=""
            while IFS= read -r b; do
                [ -n "$b" ] || continue
                # Captured, then matched from a here-string: a pipe into an
                # early-exit matcher can read a match as a miss (issue 1077).
                # An unknown board has no row and provisions nothing.
                pk="$(python3 "$repo_root/scripts/lib/index_tool.py" board-packages "$b" 2>/dev/null)" || pk=""
                if nros_grep_q -Fx arm-none-eabi-gcc <<<"$pk"; then
                    need=arm-gcc
                fi
            done <<<"$ub"
            if [ -n "$need" ]; then
                printf '%s\tneeds:%s\n' "$label" "$need"
            else
                printf '%s\n' "$label"
            fi
        done
        for b in "${scaffold_boards[@]}"; do echo "scaffold:$b"; done
        exit 0
    fi
    if ! nros_grep_q -Fx -- "$NROS_GATE_UNIT" <<<"$all_units"; then
        echo "check-template-copy-out: no unit named \`$NROS_GATE_UNIT\` (NROS_GATE_LIST_UNITS=1 lists them)" >&2
        exit 1
    fi
    mine="$NROS_GATE_UNIT"
    owned() { [ "$1" = "$mine" ]; }
    self_test_unit=0
    owned "@self-test" && self_test_unit=1
    kept=()
    for entry in "${buildable[@]}"; do
        owned "$(project_label "${entry%%$'\t'*}" "${entry#*$'\t'}")" && kept+=("$entry")
    done
    buildable=("${kept[@]}")
    kept=()
    for b in "${scaffold_boards[@]}"; do
        owned "scaffold:$b" && kept+=("$b")
    done
    scaffold_boards=("${kept[@]}")
fi
if [ -n "$part" ]; then
    kept=()
    for entry in "${buildable[@]}"; do
        rc=0
        up="$(unit_part "${entry%%$'\t'*}" "${entry#*$'\t'}")" || rc=$?
        if [ "$rc" -ne 0 ]; then
            label="$(project_label "${entry%%$'\t'*}" "${entry#*$'\t'}")"
            if [ "$rc" -eq 2 ]; then
                echo "check-template-copy-out: $label has boards on both sides of --part; split the project or teach the split" >&2
            else
                echo "check-template-copy-out: could not read $label's board facts to place it in a part (nros dev image board-facts)" >&2
            fi
            exit 2
        fi
        [ "$up" = "$part" ] && kept+=("$entry")
    done
    buildable=("${kept[@]}")
    # A scaffold has no project to classify until it is scaffolded, so every
    # scaffold is `no-zephyr`; one that turns out to take the Zephyr road
    # fails there (see build_cross), never skips.
    [ "$part" = zephyr ] && scaffold_boards=()
    [ "$part" = zephyr ] && self_test_unit=0
    echo "check-template-copy-out: part $part keeps ${#buildable[@]} project(s) and ${#scaffold_boards[@]} scaffold(s)"
    # A whole part with no unit is a split that lost its side, not a part with
    # nothing to do: each part exists because some unit takes its road.
    if [ -z "$shard" ] && [ "${#buildable[@]}" -eq 0 ] && [ "${#scaffold_boards[@]}" -eq 0 ]; then
        echo "check-template-copy-out: --part $part holds no unit — the split or discovery broke; that is not a pass." >&2
        exit 1
    fi
fi
if [ -n "$shard" ]; then
    units_file="$(mktemp "${TMPDIR:-/tmp}/nros-template-units.XXXXXX")" || exit 2
    {
        [ "$self_test_unit" -eq 0 ] || echo "@self-test"
        for entry in "${buildable[@]}"; do
            project_label "${entry%%$'\t'*}" "${entry#*$'\t'}"
            echo
        done
        for b in "${scaffold_boards[@]}"; do echo "scaffold:$b"; done
    } > "$units_file"
    shard_args=("$units_file" "$repo_root/.config/template-copy-out-weights.txt" "$shard")
    [ -z "$preload_last" ] || shard_args+=(--preload-last "$preload_last")
    rc=0
    mine="$(python3 "$repo_root/scripts/build/gate-shard.py" "${shard_args[@]}")" || rc=$?
    rm -f "$units_file"
    if [ "$rc" -ne 0 ]; then
        echo "check-template-copy-out: could not compute shard $shard (gate-shard.py rc=$rc)" >&2
        exit 2
    fi
    echo "check-template-copy-out: shard $shard builds: $(printf '%s ' $mine)"
    owned() { nros_grep_q -Fx -- "$1" <<<"$mine"; }
    kept=()
    for entry in "${buildable[@]}"; do
        owned "$(project_label "${entry%%$'\t'*}" "${entry#*$'\t'}")" && kept+=("$entry")
    done
    buildable=("${kept[@]}")
    kept=()
    for b in "${scaffold_boards[@]}"; do
        owned "scaffold:$b" && kept+=("$b")
    done
    scaffold_boards=("${kept[@]}")
    owned "@self-test" || self_test_unit=0
fi
# The self-test is a unit like any other: the split run that owns it runs it
# first, as the unsplit recipe does, and a red control stops the run.
if [ "$self_test_unit" -eq 1 ]; then
    bash "$repo_root/scripts/check-template-copy-out.sh" --self-test || exit 1
fi

# Every HOST project runs `nros configure` + `nros build`; ask for their tools once,
# before any copy is made (see `preflight_judge`).
has_host=0
for entry in "${buildable[@]}"; do
    hb="$(project_boards "${entry%%$'\t'*}" "${entry#*$'\t'}")" || hb=""
    case $'\n'"$hb"$'\n' in *$'\n'linux$'\n'*) has_host=1; break ;; esac
done
if [ "$has_host" -eq 1 ] && ! preflight_host_tools; then
    exit 1
fi

# The scaffolded workspaces: every run, unless the caller named templates
# and not `scaffold`.
run_scaffolds=1
if [ "${#wanted[@]}" -gt 0 ]; then
    run_scaffolds=0
    for w in "${wanted[@]}"; do [ "$w" = scaffold ] && run_scaffolds=1; done
fi
# phase-489 — every project and scaffold is an independent unit (its own
# scratch copy, its own cargo/cmake root), so they build
# `$NROS_TEMPLATE_COPY_OUT_JOBS` at once (`scripts/build/gate-units.sh`) and
# report in the order they ran serially. Serial, this gate was 905 s of
# `check::build` at 3044 CPU-seconds on a 48-CPU host.
units=()
for entry in "${buildable[@]}"; do units+=("p"$'\t'"$entry"); done
if [ "$run_scaffolds" -eq 1 ]; then
    for b in "${scaffold_boards[@]}"; do units+=("s"$'\t'"$b"); done
fi
_tco_unit() {
    local kind="${1%%$'\t'*}" rest="${1#*$'\t'}"
    if [ "$kind" = s ]; then
        run_scaffold "$rest"
    else
        run_one "${rest%%$'\t'*}" "${rest#*$'\t'}"
    fi
}
jobs="$(nros_gate_unit_jobs NROS_TEMPLATE_COPY_OUT_JOBS)" || exit 2
echo "check-template-copy-out: building ${#buildable[@]} project(s) from a copy of the tracked file set, $jobs at a time"
fail=0
fail_build=0
missing_tool=0
strict_missing=0
verified=0
if [ "${#units[@]}" -gt 0 ]; then
    nros_gate_scratch reports template-copy-out-reports || exit 3
    nros_gate_units "$jobs" "$reports" _tco_unit "${units[@]}"
    for i in "${!units[@]}"; do
        nros_gate_unit_report "$reports" "$i" 0 4
        case "$NROS_GATE_UNIT_RC" in
            0) verified=$((verified + 1)) ;;
            4) : ;;
            2) fail=1; missing_tool=1 ;;
            6) fail=1; strict_missing=1 ;;
            *) fail=1; fail_build=1 ;;
        esac
    done
    rm -rf -- "$reports"
fi
for tmpl in "${skipped[@]}"; do
    echo "  $tmpl: skipped — declares no [image.*]"
done

if [ "$fail" -ne 0 ]; then
    if [ "$missing_tool" -ne 0 ]; then
        # The summary must not assert a cause the run did not establish: a
        # missing CLI is not evidence about any template.
        echo "check-template-copy-out: FAILED — see above; at least one template" >&2
        echo "  could not be built because the tool was missing, which is not a" >&2
        echo "  finding about the template." >&2
    elif [ "$strict_missing" -ne 0 ] && [ "$fail_build" -eq 0 ]; then
        echo "check-template-copy-out: FAILED — a project's precondition is absent and" >&2
        echo "  NROS_CHECK_SKIP_STRICT=1 makes that a failure; no template was found broken." >&2
    else
        echo "check-template-copy-out: FAILED — a template a user copies does not build." >&2
    fi
    exit 1
fi
# Issue 2219: a run that had units in scope and built none of them has
# verified nothing, whatever each skip's reason, so it is not a pass. This used
# to hold only for a whole-tree run or a shard owning a host unit; a run of
# cross and Zephyr projects alone printed "OK — 0 project(s) built" on every
# merge group while five Zephyr projects sat NOT VERIFIED. Each skip is still
# in the ledger above; this line is about the lane's verdict.
in_scope=${#buildable[@]}
[ "$run_scaffolds" -eq 1 ] && in_scope=$((in_scope + ${#scaffold_boards[@]}))
if ! built_nothing_verdict "$in_scope" "$verified"; then
    exit 1
fi
echo "check-template-copy-out: OK — $verified project(s) built; any NOT VERIFIED one is listed above and in the lane's skip ledger"
