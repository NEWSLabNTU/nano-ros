#!/usr/bin/env bash
#
# The checkout the self-hosted fixture lanes build in. phase-489 W6; since
# #5203 every job starts it CLEAN (see "EVERY JOB STARTS CLEAN" below).
#
# usage: scripts/ci/fixture-tree.sh sync           sweep the tree's disk, then bring it to this job's commit
#        scripts/ci/fixture-tree.sh reports <dest>  copy THIS run's junit and logs to <dest>
#        scripts/ci/fixture-tree.sh path           print where the tree lives
#        scripts/ci/fixture-tree.sh sweep [args]   sweep the tree's disk BEFORE a build
#        scripts/ci/fixture-tree.sh --self-test
#
# WHAT THIS IS FOR
#
# The fixture lanes (run-matrix tier 1 / tier 2, the tier-2 nightly) spend
# 30-45 min in `just build <lane>`, and every run of them started cold:
# `actions/checkout` runs `git clean -ffdx` in `_work/<repo>/<repo>`, which
# deletes `build/`, every `generated/`, every leaf build dir and every target
# dir. sccache kept the rustc half warm and nothing else.
#
# A user's checkout is not like that. They pull and run `just build <lane>`
# again, and the build system decides what is stale. That is the chain this
# lane exists to exercise (the user's rule: CI runs the commands the way the
# user would — prereq -> build -> test), so the fix is to give the lane a tree
# that behaves like a user's, not to cache build outputs on the side.
#
# WHY NOT JUST `clean: false`
#
# The `_work/<repo>/<repo>` checkout is SHARED by every job on the runner, and
# queue L3 (merge-gating, several times a day) and the W2 gate siblings MUST
# start clean (issue 0196 / 1476: a gate may not pass on an earlier job's
# leftovers). Their `git clean -ffdx` would wipe a warm tree between two nightly
# runs, and `-ff` also removes a nested repository, so the tree cannot live
# inside that checkout either. It lives BESIDE it:
#
#     _work/<repo>/<repo>             actions/checkout, cleaned every job
#     _work/<repo>/nros-fixture-tree  this tree; on a contained runner `_work`
#                                     is the container's own volume, so the
#                                     tree goes with it at job end (#5203)
#
# The workflow names the same place as the job's run default,
# `${{ github.workspace }}/../nros-fixture-tree`;
# `check-fixture-tree-persistence` holds the two spellings together.
#
# WHAT `sync` DOES — exactly a user's `git pull` + `git submodule update`
#
#   * fetch this job's commit FROM the job's own checkout (local transport, no
#     network, no credentials) and check it out detached, `--force`: a tracked
#     file an earlier job modified or deleted is restored. Git rewrites ONLY the
#     paths whose content differs, so an unchanged source keeps its mtime and
#     the mtime-keyed freshness of ninja and cargo stays meaningful — the same
#     property a user's pull has. (A rewritten file always gets "now", newer
#     than any output, so a pull backwards in history rebuilds too.)
#   * `git submodule update --recursive --force` for the submodules an earlier
#     job initialised, so none sits at an old pin while a provisioning verb
#     reports it `[already present (skip)]` (the trap self-hosted-clean-tree.sh
#     describes). Which submodules exist is still `just setup <scope>`'s call.
#   * REMOVE every untracked and ignored file, in the tree and in each
#     initialised submodule (`git clean -ffdx`); object stores are kept.
#
# EVERY JOB STARTS CLEAN (#5203, the user's ruling of 2026-12-05: "the runner
# should clean up the env before running the next task", with the speed coming
# from the shared compiler cache). This tree used to KEEP its build output
# between jobs, as a user's checkout does, and reset it only every 7 days. Two
# things went wrong with that. A warm tree is state one job hands the next, so
# a result could depend on which job ran before it; and a release-branch job
# inherited main's untracked leftovers (issue 3122: a file main generates and
# ignores was neither tracked nor ignored on the release branch). So nothing
# an earlier job wrote survives into this one. On a contained runner the tree
# is in the job's own `_work` volume and starts empty anyway; this clean is
# what makes an uncontained runner, whose tree persists on disk, start the
# same way. The rustc half of the cold build is served by sccache
# (scripts/build/shared-cache.sh), whose SCCACHE_BASEDIRS names this tree's
# path, so a rebuild is a cache hit across jobs and hosts.
#
# WHAT `reports` IS FOR — issue 1991
#
# Kept files include REPORTS: the nextest junit and the fixture-build logs.
# A job whose tests never ran left the previous run's junit in place, and the
# upload shipped it as this run's: nightly 40073092367 (2026-10-24) failed in
# `just build tier2-nightly`, ran no test, and uploaded a junit dated
# 2026-10-21 naming three failures. So `sync` stamps the run's start, and
# `reports <dest>` copies only the reports written AFTER it, keeping their
# paths relative to the tree. Upload <dest>, never the tree;
# `check-fixture-tree-persistence` R4 holds every tree job to that.
#
# One job runs on a runner at a time, so the tree has one writer.
set -euo pipefail

say() { printf 'fixture-tree: %s\n' "$*"; }
die() { printf 'fixture-tree: FAIL — %s\n' "$*" >&2; exit 1; }

TREE_NAME=nros-fixture-tree
RUN_MARK=nros-fixture-tree-run-start   # under .git/; its mtime is this run's start

# The tree for a checkout at $1: a SIBLING of it, never inside it.
tree_for() { printf '%s/%s' "$(dirname "$1")" "$TREE_NAME"; }

# reinit_git_dir <tree>: replace the superproject's git dir with an empty one,
# KEEPING `.git/modules`. Each initialised submodule's worktree has a `.git`
# FILE pointing into `modules/`, so deleting it left every such gitlink
# dangling, and the next `submodule update` exited 128 ("not a git repository";
# 241, 7 of 18 submodules, 2026-12-02). Their stores are their own; only the
# superproject's was unusable. ONE spelling, for both re-init paths below.
reinit_git_dir() {
    local tree="$1" kept="" gd mods
    # Asked of git while it can still answer; a tree whose metadata is
    # unreadable is still one `git init` made, so its git dir is `.git`.
    gd="$(git -C "$tree" rev-parse --path-format=absolute --git-common-dir 2>/dev/null)" || gd="$tree/.git"
    mods="$gd/modules"
    if [ -d "$mods" ]; then
        kept="$(mktemp -d "$tree/.fixture-tree-modules.XXXXXX")"
        mv "$mods" "$kept/modules"
    fi
    rm -rf "$gd"
    git init -q "$tree"
    if [ -n "$kept" ]; then
        gd="$(git -C "$tree" rev-parse --path-format=absolute --git-common-dir)"
        mv "$kept/modules" "$gd/modules"
        rmdir "$kept"
    fi
}


sync_tree() {
    local src="$1" tree="$2"
    [ -e "$src/.git" ] || die "no checkout at $src"
    src="$(cd "$src" && pwd -P)"
    mkdir -p "$tree"
    tree="$(cd "$tree" && pwd -P)"
    case "$tree/" in
        "$src"/*) die "the tree ($tree) is inside the job checkout ($src): its \`git clean -ffdx\` would remove it" ;;
    esac
    # Issue 2240: every `git -C "$tree"` below must answer about the TREE. When
    # its `.git` is unusable (the broken-store case below), git keeps walking up
    # and would answer about whatever repository holds the tree, so the
    # "unreadable" probe reads as healthy and the sync then fetches, prunes and
    # force-checks-out into THAT repository. Measured: with the self-test's
    # scratch dir inside a clone, this did exactly that to the clone. Discovery
    # stops at the tree's parent, so a broken tree can only fail to resolve.
    export GIT_CEILING_DIRECTORIES="${GIT_CEILING_DIRECTORIES:+$GIT_CEILING_DIRECTORIES:}$(dirname "$tree")"
    local want
    want="$(git -C "$src" rev-parse HEAD)"

    local fresh=0
    if [ ! -e "$tree/.git" ]; then
        say "creating $tree (first run on this runner: the build is cold)"
        git init -q "$tree"
        fresh=1
    elif ! git -C "$tree" rev-parse --git-dir >/dev/null 2>&1 \
        || ! git -C "$tree" rev-parse --is-shallow-repository >/dev/null 2>&1; then
        # Unreadable git METADATA (a killed job, a corrupt store). The build
        # output is not affected: re-create the git dir alone; the checkout
        # below restores tracked content over the worktree.
        say "the tree's git dir is unreadable — re-initialising it"
        reinit_git_dir "$tree"
        fresh=1
    fi
    # Paths inside the git dir are ASKED of git, never modelled (issue 1336).
    local lock
    lock="$(git -C "$tree" rev-parse --path-format=absolute --git-path index.lock)"
    # Every report written from here on is this run's (`reports`).
    : > "$(git -C "$tree" rev-parse --path-format=absolute --git-path "$RUN_MARK")"
    # A lock at job start is a killed job's: one job per runner, one writer.
    # EVERY lock, not just index.lock: a killed fetch leaves `shallow.lock`
    # (241, nros12 tier 1, 2026-12-02: the next `--depth=1` fetch failed on
    # it), and a killed submodule update leaves locks under `modules/`. Not
    # `nros-provision/*.lock`: those are provisioning's flock files, kept on
    # purpose, and deleting one while it is held splits the lock in two.
    if [ -f "$lock" ]; then
        say "removing a stale index.lock (an earlier job was killed mid-checkout)"
        rm -f "$lock"
    fi
    local gitdir stale stales=()
    gitdir="$(git -C "$tree" rev-parse --path-format=absolute --git-common-dir)"
    mapfile -t stales < <(find "$gitdir" -path "$gitdir/nros-provision" -prune -o -name '*.lock' -type f -print)
    wait $! || die "could not list the locks under $gitdir"
    for stale in "${stales[@]}"; do
        say "removing a stale lock: ${stale#"$gitdir"/} (an earlier job was killed)"
        rm -f "$stale"
    done


    local before=none
    before="$(git -C "$tree" rev-parse -q --verify HEAD 2>/dev/null || echo none)"
    # The tree is shaped like the checkout actions/checkout made: the same
    # `origin` URL and the same `refs/remotes/origin/*` (gates read
    # `origin/main` as their baseline — submodule-pins does), and SHALLOW
    # wherever that checkout is (`--update-shallow`), so an ancestry question
    # gets the same NOT VERIFIED answer it gets there (issue 1476), never a
    # verdict from history the tree happens to remember.
    local url
    url="$(git -C "$src" remote get-url origin 2>/dev/null || true)"
    if [ -n "$url" ]; then
        git -C "$tree" remote get-url origin >/dev/null 2>&1 \
            && git -C "$tree" remote set-url origin "$url" \
            || git -C "$tree" remote add origin "$url"
    fi
    # `--depth=1`, like actions/checkout's own fetch: the tree decides its
    # shallow boundary itself rather than inheriting whatever the job
    # checkout's object store remembers. (Without it, run 38336863204 died in
    # the fetch: "Failed to traverse parents of commit …".)
    fetch_head() {
        git -C "$tree" fetch -q --depth=1 --no-tags --prune "$src" \
            "+HEAD:refs/nros/fixture-tree-head" "+refs/remotes/origin/*:refs/remotes/origin/*"
    }
    if ! fetch_head; then
        # Readable but unusable (a store missing objects its refs name).
        say "the tree's git state is unusable — re-initialising its git dir"
        reinit_git_dir "$tree"
        : > "$(git -C "$tree" rev-parse --path-format=absolute --git-path "$RUN_MARK")"
        [ -z "$url" ] || git -C "$tree" remote add origin "$url"
        fetch_head
    fi
    [ "$(git -C "$tree" rev-parse refs/nros/fixture-tree-head)" = "$want" ] \
        || die "fetched $(git -C "$tree" rev-parse refs/nros/fixture-tree-head), want $want"
    # Refresh the index FIRST. A file whose stat moved but whose content did not
    # (a touch, a restore) is otherwise "dirty" to `checkout --force`, which then
    # rewrites it with a new mtime and re-stales everything built from it —
    # the treadmill a user's pull does not have. Measured in --self-test.
    git -C "$tree" update-index -q --refresh >/dev/null 2>&1 || true
    git -C "$tree" checkout -q --force --detach "$want"
    local got
    got="$(git -C "$tree" rev-parse HEAD)"
    [ "$got" = "$want" ] || die "tree is at $got after checkout, want $want"
    # `checkout --force` restores tracked content; refuse to go on if it did not.
    if [ -n "$(git -C "$tree" status --porcelain --untracked-files=no --ignore-submodules=all)" ]; then
        git -C "$tree" status --short --untracked-files=no --ignore-submodules=all >&2
        die "tracked files still differ from $want after the checkout"
    fi
    if [ "$before" = none ]; then
        say "checked out $want"
    elif [ "$before" = "$want" ]; then
        say "already at $want (a re-run of the same commit)"
    else
        say "moved $before -> $want ($(git -C "$tree" diff --name-only "$before" "$want" 2>/dev/null | wc -l) path(s) rewritten; the rest keep their mtimes)"
    fi

    # Every job starts clean (#5203): nothing an earlier job built or left
    # survives, in the tree or in an initialised submodule. `-ff` also removes
    # a nested repository an earlier job cloned; a submodule's own worktree is
    # a gitlink path and is kept, and its store is under `.git/modules`.
    local left
    left="$(git -C "$tree" clean -ffdxn | wc -l)"
    git -C "$tree" clean -ffdxq

    # Initialised submodules follow the new pins, like a user's
    # `git submodule update` after a pull. Uninitialised ones stay that way.
    if [ -f "$tree/.gitmodules" ] && [ -n "$(git -C "$tree" submodule status 2>/dev/null | grep -v '^-' || true)" ]; then
        git -C "$tree" submodule sync -q --recursive
        git -C "$tree" submodule update --recursive --force
        git -C "$tree" submodule foreach --quiet --recursive 'git clean -ffdxq'
    fi
    say "cleaned: $left untracked or ignored path(s) an earlier job left were removed"

    if [ -n "${GITHUB_ENV:-}" ]; then
        echo "NROS_FIXTURE_TREE=$tree" >> "$GITHUB_ENV"
    fi
    say "ready: $tree"
}

# The reports this run wrote, copied to $2 at their tree-relative paths. The
# globs are the ones the upload steps named before issue 1991's fix; a file
# older than the run mark is an earlier run's and is left behind, counted.
# Sweep the tree's disk before this job builds into it. Issue 2191.
#
# The workflows' own sweep step runs LAST, and a run that fills the volume
# cannot reach it: the runner writes every step's script to `_work/_temp`
# first, so after ENOSPC each later step dies as `No space left on device :
# '…/_temp/<id>.sh'` without starting (run 41280184109). Nothing then frees
# the space, and every later job fails the same way. The between-jobs sweep in
# `runner-loop-container.sh` cannot either: it runs on the HOST, and this tree
# lives in the container's own `_work` volume.
#
# So each job sweeps first, from inside, with the tree as the checkout to sweep.
# `sync` does it before it writes anything, which keeps the sync step directly
# after checkout (check-fixture-tree-persistence R3); a job with no sync step
# (queue L3) runs `sweep` as its own step. The tree's host target dirs are where cargo-sweep's 127.5 GiB was. `--disk` only:
# this job's own Runner.Worker is alive, so a process sweep would skip anyway.
# Never fails the job: a sweep that cannot run leaves the build to fail on its
# own evidence.
sweep_tree() {
    local tree="$1"; shift
    if [ ! -e "$tree/.git" ]; then
        say "no tree at $tree yet — nothing from an earlier run to sweep"
        return 0
    fi
    say "sweeping $tree before this job builds into it"
    NROS_RUNNER_REPO_ROOT="$tree" "$(dirname "$0")/runner-sweep.sh" --disk --provision "$@" \
        || say "(sweep reported a problem — continuing)"
    return 0
}

collect_reports() {
    local tree="$1" dest="$2" mark
    [ -e "$tree/.git" ] || die "no fixture tree at $tree (did \`sync\` run?)"
    mark="$(git -C "$tree" rev-parse --path-format=absolute --git-path "$RUN_MARK")"
    [ -f "$mark" ] || die "no run mark at $mark: \`sync\` did not run in this job, so no report can be told from an earlier run's"
    mkdir -p "$dest"
    dest="$(cd "$dest" && pwd -P)"
    local fresh=0 stale=0 f
    while IFS= read -r -d '' f; do
        # Not OLDER than the mark: file times come from a coarse kernel clock,
        # so a report written just after `sync` can tie it. A tie is this run's.
        if ! [ "$mark" -nt "$tree/$f" ]; then
            (cd "$tree" && cp --parents -p -- "$f" "$dest/")
            fresh=$((fresh + 1))
        else
            stale=$((stale + 1))
        fi
    done < <(cd "$tree" && {
        # #6226 -- `junit*.scope` is the scope the run was narrowed by, which
        # the solo re-run restores; without it the re-run runs un-narrowed.
        [ ! -d target/nextest ] || find target/nextest -type f \( -name 'junit*.xml' -o -name 'junit*.scope' \) -print0
        [ ! -d build ] || find build -type f -name '*.log' -print0
        [ ! -d tmp ] || find tmp -mindepth 1 -maxdepth 1 -type d -name 'build-test-fixtures-*' \
            -exec find {} -type f \( -name '*.log' -o -name '*.joblog' \) -print0 \;
    })
    say "reports: $fresh written by this run copied to $dest; $stale from earlier runs left behind"
}

self_test() {
    local t
    t="$(mktemp -d)"
    trap 'rm -rf "$t"' RETURN
    export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
    # Issue 1905 -- `sync_tree` appends to `$GITHUB_ENV`, and inherited from a
    # CI step that is the JOB's file: every later step read this sandbox's
    # path as the fixture tree. Point it at a file of our own, which also lets
    # the writer be checked below.
    local GITHUB_ENV="$t/github-env"
    : >"$GITHUB_ENV"
    local ok=0 bad=0
    pass() { echo "  ok   $*"; ok=$((ok + 1)); }
    fail() { echo "  FAIL $*"; bad=$((bad + 1)); }

    # Every sweep this test causes runs inside the sandbox (issue 2682). `sync`
    # sweeps before it syncs, and the sweep resolves its roots from the
    # environment: inherited, `SCCACHE_DIR` and `NROS_ZEPHYR_BUILD_ROOT` named
    # the developer's shared caches (32 GB and 88 GB, about 250,000 files on
    # newslab-server-241), so the self-test walked both with `du`, and the
    # `sync` case ran a LIVE sweep there, which may evict, and wrote its
    # high-water mark into the real `~/.local/state`. Under another gate's I/O
    # load those walks took the self-test past 120 s. Each root is named here,
    # under `$t`, so no path outside the sandbox is reachable.
    in_sandbox() {
        NROS_SWEEP_STATE_DIR="$t/state" NROS_SWEEP_WORK="$t/work" NROS_HOME="$t/home" \
            XDG_STATE_HOME="$t/xdg-state" SCCACHE_DIR="$t/sccache" NROS_ZEPHYR_BUILD_ROOT="" \
            "$@"
    }

    local ws="$t/_work/repo/repo" tree
    mkdir -p "$ws"
    git init -q "$ws"
    printf 'a\n' > "$ws/a.c"; printf 'b\n' > "$ws/b.c"
    # Build output is IGNORED, as in the repository: the sync removes untracked
    # files the commit does not ignore (issue 3122).
    printf 'build/\ntarget/\ntmp/\n' > "$ws/.gitignore"
    git -C "$ws" add a.c b.c .gitignore && git -C "$ws" commit -qm one
    tree="$(tree_for "$ws")"
    [ "$tree" = "$t/_work/repo/$TREE_NAME" ] && pass "tree is a sibling of the checkout" \
        || fail "tree_for gave $tree"

    sync_tree "$ws" "$tree" >/dev/null
    [ "$(git -C "$tree" rev-parse HEAD)" = "$(git -C "$ws" rev-parse HEAD)" ] \
        && pass "first sync checks out the job's commit" || fail "first sync HEAD"
    [ "$(cat "$GITHUB_ENV")" = "NROS_FIXTURE_TREE=$tree" ] \
        && pass "sync exports the tree to the step environment file it was given" \
        || fail "GITHUB_ENV holds '$(cat "$GITHUB_ENV")'"

    # An earlier job's output is removed, ignored or not (#5203: every job
    # starts clean); a tracked edit it left is undone.
    printf 'build/\n' > "$(git -C "$tree" rev-parse --path-format=absolute --git-path info/exclude)"
    mkdir -p "$tree/build" "$tree/gen"; echo out > "$tree/build/obj"; echo g > "$tree/gen/page.md"
    mkdir -p "$tree/nested" && git init -q "$tree/nested"
    echo junk >> "$tree/a.c"; rm "$tree/b.c"
    said="$(sync_tree "$ws" "$tree")"
    [ ! -e "$tree/build/obj" ] && pass "an earlier job's ignored build output is removed" || fail "ignored build output kept"
    [ ! -e "$tree/gen/page.md" ] && pass "an earlier job's untracked, unignored file is removed (issue 3122)" \
        || fail "untracked leftover kept"
    [ ! -e "$tree/nested" ] && pass "a nested repository an earlier job cloned is removed" || fail "nested repo kept"
    [[ "$said" == *"cleaned: 3 "* ]] && pass "sync says how much an earlier job left" || fail "clean count: $said"
    [ "$(cat "$tree/a.c")" = a ] && [ -f "$tree/b.c" ] \
        && pass "a modified/deleted tracked file is restored" || fail "tracked state not restored"

    # A new commit rewrites only what changed: the unchanged file keeps its mtime.
    touch -d '2002-02-02' "$tree/a.c" "$tree/b.c"
    printf 'b2\n' > "$ws/b.c"; git -C "$ws" commit -qam two
    sync_tree "$ws" "$tree" >/dev/null
    [ "$(stat -c %Y "$tree/a.c")" = "$(date -d '2002-02-02' +%s)" ] \
        && pass "an unchanged source keeps its mtime across a pull" || fail "unchanged a.c rewritten"
    [ "$(stat -c %Y "$tree/b.c")" -gt "$(date -d '2002-02-02' +%s)" ] && [ "$(cat "$tree/b.c")" = b2 ] \
        && pass "a changed source is rewritten with a newer mtime" || fail "changed b.c not rewritten"

    # Issue 3122: a move between two lines of history leaves nothing the other
    # line wrote, whatever either line's rules say, because every job starts
    # clean (#5203).
    mkdir -p "$ws/leaf" "$ws/other"
    printf '[package]\n' > "$ws/leaf/Cargo.toml"; printf '[package]\n' > "$ws/other/Cargo.toml"
    printf 'build/\ntarget/\ntmp/\n.cargo/\ngen.md\n' > "$ws/.gitignore"
    git -C "$ws" add leaf other .gitignore && git -C "$ws" commit -qm main-line
    sync_tree "$ws" "$tree" >/dev/null
    echo page > "$tree/gen.md"
    mkdir -p "$tree/leaf/target" "$tree/leaf/.cargo"
    echo o > "$tree/leaf/target/obj"; echo c > "$tree/leaf/.cargo/config.toml"
    # The other line: it does not ignore gen.md, and leaf/ is a workspace now.
    printf 'build/\ntarget/\ntmp/\n.cargo/\n' > "$ws/.gitignore"
    mkdir -p "$ws/leaf/src/pkg"; git -C "$ws" mv leaf/Cargo.toml leaf/src/pkg/Cargo.toml
    git -C "$ws" commit -qam release-line
    sync_tree "$ws" "$tree" >/dev/null
    [ ! -e "$tree/gen.md" ] \
        && pass "a file the other line ignored and this one does not is removed (issue 3122)" \
        || fail "gen.md survived the move to a line that does not ignore it"
    [ ! -e "$tree/leaf/target/obj" ] && [ ! -e "$tree/leaf/.cargo/config.toml" ] \
        && [ -f "$tree/leaf/src/pkg/Cargo.toml" ] \
        && pass "a leaf whose build root moved keeps none of its old layout's state" \
        || fail "restructured leaf kept its old build state"
    # A host core.excludesFile must not hide a path the commit does not ignore.
    echo page > "$tree/gen.md"
    printf 'gen.md\n' > "$t/host-excludes"; printf '[core]\n\texcludesFile = %s\n' "$t/host-excludes" > "$t/host-gitconfig"
    GIT_CONFIG_GLOBAL="$t/host-gitconfig" sync_tree "$ws" "$tree" >/dev/null
    [ ! -e "$tree/gen.md" ] \
        && pass "a host core.excludesFile does not shield a stray file from the clean" \
        || fail "the host's excludesFile hid gen.md from the clean"

    # Issue 1991: `reports` copies what THIS run wrote, never an earlier run's.
    mkdir -p "$tree/target/nextest/default" "$tree/tmp/build-test-fixtures-1/x"
    sync_tree "$ws" "$tree" >/dev/null
    mkdir -p "$tree/target/nextest/default" "$tree/tmp/build-test-fixtures-1/x"
    # Older than the run mark: what a report from before this run looks like.
    echo old > "$tree/target/nextest/default/junit.xml"
    echo oldlog > "$tree/tmp/build-test-fixtures-1/x/zephyr.log"
    touch -d '2001-01-01' "$tree/target/nextest/default/junit.xml" "$tree/tmp/build-test-fixtures-1/x/zephyr.log"
    local rep="$t/reports"
    said="$(collect_reports "$tree" "$rep")"
    # It SAW both old files and left them: an empty <dest> alone would also be
    # what a scan that never found them produces.
    [ -z "$(find "$rep" -type f)" ] && [[ "$said" == *"0 written by this run"*"; 2 from earlier runs"* ]] \
        && pass "a run that wrote no report uploads none, not the last run's junit" \
        || fail "stale reports: said '$said', copied: $(find "$rep" -type f)"
    echo new > "$tree/target/nextest/default/junit.xml"
    echo 'export NROS_FIXTURE_LANE=tier2' > "$tree/target/nextest/default/junit.scope"
    echo b > "$tree/tmp/build-test-fixtures-1/x/zephyr.log"
    echo j > "$tree/tmp/build-test-fixtures-1/run.joblog"
    collect_reports "$tree" "$rep" >/dev/null
    [ "$(cat "$rep/target/nextest/default/junit.xml" 2>/dev/null)" = new ] \
        && [ -f "$rep/tmp/build-test-fixtures-1/x/zephyr.log" ] && [ -f "$rep/tmp/build-test-fixtures-1/run.joblog" ] \
        && [ -f "$rep/target/nextest/default/junit.scope" ] \
        && pass "reports this run wrote are copied at their tree-relative paths, the run's scope with its junit" \
        || fail "fresh reports not copied: $(cd "$rep" && find . -type f)"
    rm -f "$(git -C "$tree" rev-parse --path-format=absolute --git-path "$RUN_MARK")"
    if (collect_reports "$tree" "$t/reports2") >/dev/null 2>&1; then
        fail "reports ran with no run mark"
    else
        pass "reports refuses when sync did not stamp this run"
    fi
    rm -rf "$tree/target" "$tree/tmp"

    # Inside the checkout is refused: the checkout's clean would remove it.
    if (sync_tree "$ws" "$ws/inner") >/dev/null 2>&1; then
        fail "a tree inside the checkout was accepted"
    else
        pass "a tree inside the checkout is refused"
    fi


    # A killed job's locks are cleared at the next start, all of them (241,
    # 2026-12-02: a stale shallow.lock failed the fetch), except provisioning's
    # flock files, which are kept on purpose.
    local gd
    gd="$(git -C "$tree" rev-parse --path-format=absolute --git-common-dir)"
    mkdir -p "$gd/nros-provision"
    : > "$gd/shallow.lock"; : > "$gd/nros-provision/held.lock"
    sync_tree "$ws" "$tree" >/dev/null
    [ ! -e "$gd/shallow.lock" ] && [ -e "$gd/nros-provision/held.lock" ] \
        && pass "a stale shallow.lock is cleared; provisioning's flock file is kept" \
        || fail "locks: shallow.lock $( [ -e "$gd/shallow.lock" ] && echo kept || echo gone ), provision lock $( [ -e "$gd/nros-provision/held.lock" ] && echo kept || echo gone )"

    # An unusable store is re-initialised WITHOUT dropping `.git/modules`: an
    # initialised submodule's `.git` file points there, and losing it left 7 of
    # 241's 18 gitlinks dangling (2026-12-02). Made unusable by deleting the
    # superproject's object store, as a killed job can.
    mkdir -p "$gd/modules/sub" "$tree/sub"
    git init -q --bare "$gd/modules/sub"
    printf 'gitdir: %s\n' "$gd/modules/sub" > "$tree/sub/.git"
    rm -rf "$(git -C "$tree" rev-parse --path-format=absolute --git-path objects)"
    local said
    said="$(sync_tree "$ws" "$tree" 2>&1)" || true
    if [[ "$said" == *"re-initialising"* ]]; then
        # The planted `sub` is untracked here, so the clean removes its
        # worktree; what must survive is the STORE its gitlink points at.
        git --git-dir="$(git -C "$tree" rev-parse --path-format=absolute --git-common-dir)/modules/sub" \
            rev-parse --git-dir >/dev/null 2>&1 \
            && [ "$(git -C "$tree" rev-parse HEAD)" = "$(git -C "$ws" rev-parse HEAD)" ] \
            && pass "a re-initialised store keeps .git/modules, so a submodule's store survives" \
            || fail "after re-init: submodule gitlink dangling, or HEAD wrong"
    else
        fail "the planted unusable store did not take the re-init path: ${said:0:200}"
    fi
    rm -rf "$tree/sub"

    # Shaped like the job's checkout: shallow where it is, origin/* mirrored.
    local deep="$t/deep" sh="$t/_work/sh/sh" shtree
    git init -q "$deep"
    for i in 1 2 3; do echo "$i" > "$deep/f"; git -C "$deep" add f; git -C "$deep" commit -qm "c$i"; done
    mkdir -p "$(dirname "$sh")"
    git clone -q --depth=1 "file://$deep" "$sh"
    shtree="$(tree_for "$sh")"
    sync_tree "$sh" "$shtree" >/dev/null
    [ "$(git -C "$shtree" rev-parse --is-shallow-repository)" = true ] \
        && pass "a shallow job checkout gives a shallow tree (issue 1476)" || fail "tree not shallow"
    [ "$(git -C "$shtree" rev-parse -q --verify refs/remotes/origin/HEAD 2>/dev/null || true)" \
        = "$(git -C "$sh" rev-parse HEAD)" ] && [ "$(git -C "$shtree" remote get-url origin)" = "file://$deep" ] \
        && pass "origin URL and refs/remotes/origin/* mirror the job checkout" || fail "origin not mirrored"

    # The pin gate's baseline reaches the tree (issues 1952/1959). A fixture
    # lane runs `check fast` — through `just build <lane>` — INSIDE this tree,
    # and on a schedule/dispatch event its baseline is the tested commit's
    # first parent (issue 1912), which a depth-1 tree does not hold. The lane
    # runs `pin-baseline.sh provide` with the tree as its cwd, and that fetch
    # works only because `sync` mirrors the checkout's `origin` URL. Nothing
    # else asserted that composition: check-workflow-pin-baseline checks that
    # the STEP exists, not that it can succeed where it runs. So run the real
    # scripts, in the lane's order, against a tree that fetched one commit.
    local up="$t/up" pc="$t/_work/pc/pc" pctree base_sha ev="$t/schedule.json" penv="$t/pin-env"
    local here pins_out pins_rc
    here="$(cd "$(dirname "$0")" && pwd)"
    git init -q "$up"
    echo 1 > "$up/f"; git -C "$up" add f
    # A gitlink pinned identically at both commits: the gate has a pin to
    # compare and needs no submodule store.
    git -C "$up" update-index --add --cacheinfo "160000,1111111111111111111111111111111111111111,sub"
    git -C "$up" commit -qm base
    base_sha="$(git -C "$up" rev-parse HEAD)"
    echo 2 > "$up/f"; git -C "$up" commit -qam tested
    mkdir -p "$(dirname "$pc")"
    git clone -q --depth=1 "file://$up" "$pc"
    pctree="$(tree_for "$pc")"
    sync_tree "$pc" "$pctree" >/dev/null
    echo '{}' > "$ev"
    # A fixture lane's environment: CI, a schedule event, cwd = the tree.
    pin_gate() {
        (cd "$pctree" && env -u NROS_SUBMODULE_PIN_BASELINE GITHUB_ACTIONS=true \
            GITHUB_EVENT_NAME=schedule GITHUB_EVENT_PATH="$ev" GITHUB_ENV="$penv" \
            NROS_SUBMODULE_PINS_REENTRY=1 "$@" 2>&1)
    }
    pins_rc=0; pins_out="$(pin_gate bash "$here/submodule-pins-check.sh")" || pins_rc=$?
    if [ "$pins_rc" -ne 0 ] && [[ "$pins_out" == *"does not resolve, in CI"* ]]; then
        pass "a synced tree with no provide fails the pin gate closed (the issue-1952 shape)"
    else
        fail "the pin gate in an unprovided tree: rc=$pins_rc: $pins_out"
    fi
    : > "$penv"
    if pin_gate bash "$here/pin-baseline.sh" provide >/dev/null \
        && [ "$(cat "$penv")" = "NROS_SUBMODULE_PIN_BASELINE=$base_sha" ] \
        && git -C "$pctree" cat-file -e "${base_sha}^{commit}" 2>/dev/null; then
        pass "pin-baseline.sh provide, run in the tree, fetches the first parent through the mirrored origin"
    else
        fail "provide in the tree: env='$(cat "$penv")', want baseline $base_sha"
    fi
    pins_rc=0
    pins_out="$(pin_gate env NROS_SUBMODULE_PIN_BASELINE="$base_sha" bash "$here/submodule-pins-check.sh")" || pins_rc=$?
    if [ "$pins_rc" -eq 0 ] && [[ "$pins_out" == *"submodule-pins: OK"* ]]; then
        pass "after provide, the pin gate reports OK in the tree"
    else
        fail "the pin gate after provide: rc=$pins_rc: $pins_out"
    fi

    # An inherited GIT_DIR must not redirect the sync into another repository.
    local victim="$t/victim" vhead
    git init -q "$victim"; echo v > "$victim/v"; git -C "$victim" add v; git -C "$victim" commit -qm v
    vhead="$(git -C "$victim" rev-parse HEAD)"
    printf 'b3\n' > "$ws/b.c"; git -C "$ws" commit -qam three
    if in_sandbox env GIT_DIR="$victim/.git" GITHUB_WORKSPACE="$ws" NROS_BUILD_ROOT="$tree/build" \
        bash "$0" sync >/dev/null 2>&1 \
        && [ "$(git -C "$victim" rev-parse HEAD)" = "$vhead" ] && [ -f "$victim/v" ] \
        && [ "$(git -C "$tree" rev-parse HEAD)" = "$(git -C "$ws" rev-parse HEAD)" ] && [ -f "$tree/a.c" ]; then
        pass "an inherited GIT_DIR does not redirect the sync (issues 0986/0988)"
    else
        fail "an inherited GIT_DIR redirected the sync"
    fi
    if (bash "$0") >/dev/null 2>&1; then fail "a bare invocation did something"; else pass "a bare invocation refuses"; fi

    # A tree whose git metadata is broken (a killed job) recovers, clean.
    mkdir -p "$tree/build"; echo out > "$tree/build/kept"
    rm -rf "$(git -C "$tree" rev-parse --path-format=absolute --git-path objects)"
    (sync_tree "$ws" "$tree") >/dev/null 2>&1 || true
    [ "$(git -C "$tree" rev-parse HEAD 2>/dev/null)" = "$(git -C "$ws" rev-parse HEAD)" ] \
        && [ ! -e "$tree/build/kept" ] && [ "$(cat "$tree/b.c")" = b3 ] \
        && pass "a tree with a broken git store recovers, and starts clean" \
        || fail "broken git store not recovered"

    # `sweep` sweeps the TREE (its Cargo.toml / target), never the checkout the
    # script runs from — and with no tree yet it does nothing, successfully.
    local out
    printf '[package]\nname = "x"\n' > "$tree/Cargo.toml"
    mkdir -p "$t/sccache"
    mkdir -p "$tree/target/debug"; echo x > "$tree/target/debug/x"
    out="$(NROS_BUILD_ROOT="$tree/build" in_sandbox sweep_tree "$tree" --check 2>&1)" || true
    case "$out" in
        *"no cargo manifest"*) fail "sweep did not sweep the tree: $out" ;;
        *"cargo-targets:"*) pass "sweep sweeps the tree's own target dirs" ;;
        *) fail "sweep printed no cargo-targets line: $out" ;;
    esac
    # The sweep's reach stays inside the sandbox (issue 2682): the one root it
    # always reports, sccache, is the sandbox's. Without `in_sandbox` this line
    # names the developer's shared cache, which is the walk that took 120 s.
    case "$out" in
        *"sccache: "*" at $t/sccache "*) pass "sweep's sccache root is the sandbox's, not the caller's" ;;
        *) fail "sweep reached an sccache outside the sandbox: $(printf '%s\n' "$out" | grep sccache)" ;;
    esac
    # Two-sided: the checkout this script runs from has a Cargo.toml too, so
    # only a tree WITHOUT one tells "swept the tree" from "swept the wrong root".
    rm "$tree/Cargo.toml"
    out="$(NROS_BUILD_ROOT="$tree/build" in_sandbox sweep_tree "$tree" --check 2>&1)" || true
    case "$out" in
        *"no cargo manifest at the checkout root"*) pass "…and only the tree's: a tree with no Cargo.toml has none" ;;
        *) fail "sweep reached a root other than the tree: $out" ;;
    esac
    out="$(in_sandbox sweep_tree "$t/absent" --check 2>&1)" \
        && [ "${out#*nothing from an earlier run}" != "$out" ] \
        && pass "sweep with no tree yet does nothing and succeeds" \
        || fail "sweep with no tree: $out"


    echo "fixture-tree self-test: $ok ok, $bad failed"
    [ "$bad" -eq 0 ]
}

# An inherited GIT_DIR (a hook, a linked worktree, a probe) overrides
# `git -C <tree>`: `checkout --force` would then write ANOTHER repository's
# commit into the tree's worktree — measured on the first CI run of this
# script, where check-hook-repo-side-effects ran it with a victim repo's
# GIT_DIR and the tracked files of the real tree were replaced mid-build.
# Cleared for every command (issues 0986/0988).
# shellcheck source=scripts/lib/git-hook-env.sh
. "$(dirname "$0")/../lib/git-hook-env.sh"
nros_clear_inherited_git_env

# No default command: a bare invocation (a probe, a typo) must do nothing.
cmd="${1:-}"
case "$cmd" in
    sync)
        [ -n "${GITHUB_WORKSPACE:-}" ] || die "GITHUB_WORKSPACE is unset (this is a CI step)"
        sweep_tree "$(tree_for "$GITHUB_WORKSPACE")"
        sync_tree "$GITHUB_WORKSPACE" "$(tree_for "$GITHUB_WORKSPACE")"
        ;;
    reports)
        [ -n "${GITHUB_WORKSPACE:-}" ] || die "GITHUB_WORKSPACE is unset (this is a CI step)"
        [ -n "${2:-}" ] || die "usage: fixture-tree.sh reports <dest>"
        collect_reports "$(tree_for "$GITHUB_WORKSPACE")" "$2"
        ;;
    path)
        [ -n "${GITHUB_WORKSPACE:-}" ] || die "GITHUB_WORKSPACE is unset"
        tree_for "$GITHUB_WORKSPACE"; echo
        ;;
    sweep)
        [ -n "${GITHUB_WORKSPACE:-}" ] || die "GITHUB_WORKSPACE is unset (this is a CI step)"
        shift
        sweep_tree "$(tree_for "$GITHUB_WORKSPACE")" "$@"
        ;;
    --self-test) self_test ;;
    *) die "usage: fixture-tree.sh sync | reports <dest> | path | sweep [args] | --self-test (got '${cmd}')" ;;
esac
