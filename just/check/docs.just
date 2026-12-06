# nano-ros gates: docs
#
# The three numbered doc series, the book, and the api-parity ledger.
#
# One of the topic files `just/check.just` imports. The names stay FLAT -- a
# gate is still `just check <name>` -- because `import` merges definitions
# rather than namespacing them, and ~350 references across docs, scripts and
# workflows spell them that way.
#
# Adding a gate here does not touch any other file, which is the point: for
# most of this repo's life every new gate appended to ONE file, and
# `just/check.just` became the worst conflict surface in the tree at 48 of
# 300 commits.

# Phase 379 — the user API against the ROS 2 client library it mirrors. This is
# the LEDGER gate, not the parity gate: it checks that every ledger row names a
# verdict the tool knows and gives a reason, and that the correlator's own
# matching rules still hold (a defaulted parameter must not read as a
# divergence -- that bug reported all 11 of the C++ lane's first "findings").
#
# Buildless: no clang, no ROS, no nightly. The full comparison needs all three,
# so it is `just api-parity`, not a gate. `--check` joins this recipe in W2,
# once the ledger classifies the ~2000 rows the first report found; wiring a
# gate that fails on all of them today is how a gate gets switched off.
#
# phase-428 W6 — a ledger row may not cite a file that does not exist.
#
# The ledger validates existence in ONE direction: `--check` fails on an
# unledgered difference and nothing asks whether a row still has a subject. The
# sweep found rows citing `rclcpp_compat.hpp` (deleted in step A) and two probe
# files renamed by W-B5. A reason naming a deleted file is a reason nobody can
# check — the campaign's own "nothing validates a REASON", at the ledger.
#
# Cheap and mechanical: it stats cited repo-relative paths. It does NOT check
# line numbers, whether the reason is still true, or whether the row's subject
# still exists — those need the extractor, so a green here is narrower than it
# looks and the script says so.
[private]
ledger-orphan-refs:
    @python3 scripts/check-ledger-orphan-refs.py

# issue 1351 — a ledger key must be one the report can PRINT.
#
# The sibling of `ledger-orphan-refs`, one field over: that gate asks whether a
# row's REASON names a file that exists, this one asks whether its KEY is a
# spelling `correlate.normalize` can ever emit. Both exist because `--check`
# walks the differences and asks the ledger, and nothing walks the ledger and
# asks whether a row can be answered at all.
#
# Buildless and derived: it re-uses the correlator's own normalisation rather
# than an authored list of bad spellings, so a new fold (`TYPE_SYNONYMS`, the
# `*State` / `*Base` collapses) tightens it with no edit here.
#
# Measured 4 of 2770 rows on the day it landed and all four were real — two
# `rust:NodeCtx::*` rows phase-430 W4 wrote while the extractor could not reach
# `NodeCtx`, plus two C++ constructor rows that had been inert since they were
# written. It does NOT ask whether a well-spelled key has a subject; that is
# issue 1323 and it needs the extractor.
[private]
ledger-key-spelling:
    @python3 scripts/check-ledger-key-spelling.py

# Check the API-parity ledger and the correlator's matching rules.
[group("check")]
api-parity-ledger:
    @python3 scripts/api-parity.py --self-test
    @python3 scripts/gen-api-comparison.py --self-test

# phase-515 W0.d — a code comment may not quote a symbol that exists nowhere.
# The ledger's prose has been held to the tree since W0.b/W0.c; comments under
# `packages/` and `examples/` quoted 2,365 names that resolved nowhere when this
# was written. History is struck inline (~~`old_name`~~), another project's
# name is listed in `scripts/check/comment-foreign-names.txt`. Scope: all of
# `packages/` and `examples/`.
[group("check")]
comment-names:
    @python3 scripts/check/check-comment-names.py

# Every `nros…` identifier the book quotes must exist in the tree. The
# 2026-08-21 persona review's dominant failure class was prose naming renamed
# or never-existing symbols (max_callbacks_per_spin, nros_board_init_clocks,
# try_recv_safe…) — plausible spellings nothing failed on until a reader typed
# them. First run of this gate caught 8 more.
[private]
book-identifiers:
    @python3 scripts/check-book-identifiers.py

# Every relative link in the book must resolve. `check-doc-refs` answers a
# different question — "does issue 0123 exist?", by ID, and deliberately
# resolves through `archived/` — so a book link naming the pre-archival PATH
# keeps it green while the rendered page 404s. Nine links were dead this way;
# seven were plain depth errors (`../../docs/…` from `book/src/<dir>/` is
# `book/docs/…`). Buildless: reads tracked files, resolves paths, no mdbook.
[private]
book-links:
    # The pool inventory is GENERATED and not tracked, so on a fresh clone it
    # does not exist and every link to it reads as dead. `just book` and the
    # docs workflow already generate it before mdbook; this gate has to as
    # well, and it cannot rely on `check-pool-inventory` running first —
    # `check-fast` runs gates in PARALLEL, so that would be a race that passes
    # locally and fails in CI, or vice versa.
    @python3 scripts/gen-pool-inventory.py >/dev/null
    @python3 scripts/gen-config-reference.py >/dev/null
    @python3 scripts/check-book-links.py

# phase-532 W8 (RFC-0123 D8) — each book holds only its reader's pages. Folds
# the page-map check (every page of either book has one row in
# `book/page-map.toml`; both SUMMARY.md files are what the map renders) and
# adds: no user page under `internals/` (the Internals book's URL prefix), no
# contributor lead or heading in the user book, and the two GITIGNORED
# generated user pages rendered in memory (`--stdout`, so parallel gates never
# race on the file) and held to the user-surface rules. Buildless.
[private]
book-audience:
    @python3 scripts/check-book-audience.py

# phase-537 W11 (RFC-0124 D6) — the book's contract format reference is
# ros-launch-manifest's own format reference at the tag the CLI pins, never
# retyped. The page is committed; this re-renders it from cargo's checkout of
# the pinned commit and refuses any difference, and refuses an upstream
# rendering whose keys differ from its `field_table.rs`. With no checkout (a
# clean clone that never built the CLI) it still refuses a page naming another
# pin, and reports the table comparison NOT VERIFIED. Buildless, ~0.1 s.
[private]
contract-format:
    @python3 scripts/gen-contract-format.py --check

# phase-537 W11 (RFC-0124 D7) — `reference/cli` is the CLI's own help: `nros
# --help` and `--help` of every user-tier verb and subcommand, rendered from
# this checkout's CLI with a scrubbed environment. Committed and compared byte
# for byte, so the page cannot drift from `nros --help`. No in-tree CLI, or a
# stale one (`cli-fresh` owns that failure), is NOT VERIFIED. ~1 s.
[private]
[group('needs:cli')]
cli-reference:
    @python3 scripts/gen-cli-reference.py --check

# phase-577 W7 (RFC-0135 D7) — every in-tree board key ships its talker/
# listener pair under `<board package>/examples/`, each for its board by its
# own system.toml (the rule `nros board show` reads), and each byte for byte
# what `nros new` writes now. Coverage is a ratchet over the keys still
# pending; freshness needs the in-tree CLI, and is NOT VERIFIED without one.
[private]
[group('needs:cli')]
board-examples:
    @python3 scripts/gen-board-examples.py --check

# A generated cmake image's fixture build dir is the CLI's answer
# (`nros dev image facts --all --json`), never a literal in examples/fixtures.toml,
# and with no fresh CLI it is UNKNOWN: such a row is never omitted by a lane
# build and never skipped by a run. The self-test (negative controls for both,
# a planted hand-written dir, a non-cmake answer) needs no CLI and runs every
# time; the derived half needs one and is NOT VERIFIED without it. ~2 s cold.
[private]
[group('needs:cli')]
fixture-cmake-build-dirs:
    @python3 scripts/check-fixture-cmake-build-dirs.py

# phase-537 W11 (RFC-0124 Principle 9) — the measured ros2/examples table in
# `reference/rclcpp-compatibility` is rendered from nros-cpp's edits.json (the
# record `edit_count.py --check` holds to the file pairs) between its markers,
# so the book cannot restate a count by hand. Buildless.
[private]
rclcpp-examples-table:
    @python3 scripts/gen-rclcpp-examples-table.py --check

# phase-537 W11 (RFC-0124 Principle 9) — `reference/system-toml` is hand-kept
# (the CLI's schema documents its keys for contributors), so its `[image.<id>]`
# key set is held to the schema instead: every key `ImageBlock` deserializes is
# on the page, and every key the table lists is one it deserializes. Buildless.
[private]
system-toml-keys:
    @python3 scripts/check-system-toml-keys.py

# phase-517 W1 — every board the book names is one `nros` accepts: an index
# `[board.*]` key or a board descriptor's `names` alias, both DERIVED per run.
# The retired host-board words (`RETIRED_BOARD_KEYS`, harvested from
# nros-entry-lower) never appear as a board, and a full board list is a generated `board-names` block (`--write` refreshes
# it). The book said `nros setup native` for weeks after phase-500 refused it,
# and listed a `stm32f4` key the index never had. Its self-test (a planted
# `nros setup native` must fail) runs on every call. Buildless, ~0.2 s.
[private]
book-board-names:
    @python3 scripts/check-book-board-names.py

# Every knob, statement and env row lists the spellings it retired; a build
# refuses most of them, so a reader who copies one from the book gets an error.
# After the phase-581 renames the book still taught `buffer_size` under
# `[knobs.xrce]` and three retired `ZENOH_TLS_*` variables as current. This
# reads the retired set from the knob registry and fails on any page outside
# `migrating/` that names one without saying it is retired. Buildless.
[private]
book-retired-names:
    @python3 scripts/check-book-retired-names.py

# phase-517 W9's book run/flash check (`check-book-board-run-sections.py`) runs
# inside `board-registry` (just/check/platform.just) since phase-522 W3.

# phase-517 W10 — every book probe track still EXTRACTS. `just probe <platform>`
# replays a QEMU chapter in a container weekly (weekly.yml); per push,
# this asserts the cheap half: each track's tags still assemble (a `probe-run`
# step keeps its `probe-expect` output block, a `variant=` selects something,
# the harness substitution matches once) and the script parses. Tracks are read
# from run-bootstrap-probe.sh's PROBE_PLATFORM table. Also builds the release
# rehearsal's checkout shape — a detached non-tip SHA with a `main` ahead of it
# — and asserts the probe tests the SHA (phase-567 W3c). Buildless, ~19 s.
[private]
book-probe-tracks:
    @python3 scripts/check-book-probe-tracks.py

# phase-517 W2 — a user chapter never assumes a nano-ros checkout. Users
# install the CLI (`install.sh`); no code block in getting-started/,
# start-here/, user-guide/, platform-guides/ or porting/ may clone this
# repository, run `bootstrap.sh`, source `activate.sh`, name `NROS_REPO_DIR`,
# run `just`, or `cd` into the checkout's `examples/`. Contributor material
# lives in internals/ — exempt by SECTION, never by a file list — and the
# parked ESP32 pages (SUMMARY "(…, dormant)") are skipped. The book cloned a
# tag 663 commits behind main for weeks. Self-test (a planted
# `git clone …/nano-ros.git` in run-a-talker.md must fail) runs every call.
# Buildless, ~0.1 s.
[private]
book-no-checkout:
    @python3 scripts/check-book-no-checkout.py

# The book's USER track (getting-started/, user-guide/, start-here/,
# platform-guides/) teaches no `just` — it is a contributor dependency a user
# does not have (phase-368 W12). An invocation is allowed only inside an
# explicitly contributor-marked block ("**Contributors (…):**" within 8
# lines). Buildless: tracked files + regex, no mdbook.
[private]
book-no-just:
    @python3 scripts/check-book-no-just.py

# phase-525 W1 (RFC-0116 D2) — the user surface names no internal id. An
# adopter reads `nros --help`, a verb's refusal and the getting-started
# chapters with no tree to look a `phase-NNN`, `issue NNNN`, `#NNNN` or
# `RFC-NNNN` up in. Subjects: every string literal under
# `packages/cli/nros-cli-core/src/cmd/`, `book/src/getting-started/` (the
# contributor-block exemption `book-no-just` uses), and the RENDERED help of
# every verb plus `nros board list`/`show` and `nros doctor --report`, which
# also hold no tier number. Baseline zero, no allowlist. The rendered half
# needs the in-tree CLI and is NOT VERIFIED (skip ledger) without one; the
# rest is buildless, ~1 s.
[private]
[group('needs:cli')]
user-surface-ids:
    @python3 scripts/check/check-user-surface-ids.py

# phase-552 W3 (RFC-0129 D6) — the diagnostic codes' generated views
# (`codes.lock`, the book reference under book/src/reference/diagnostics/) are
# fresh, no explanation file is an orphan, every code names a surface, and
# `codes.lock` keeps every code and name origin/main has: a code is never
# removed, renamed or renumbered. NOT VERIFIED (skip ledger) for that last
# check without an origin/main. Builds the dependency-free crate's generator,
# a few seconds cold.
[private]
[group('needs:git-history')]
diagnostics:
    @python3 scripts/check/check-diagnostics.py

# phase-429 W3 (RFC-0090 D1/D5) — `NROS_CODEGEN_VERSION` is an AUTHORED integer,
# and this tree's authored mirrors drift: `check-rmw-api-parity`'s map read green
# while 25 symbols disagreed with the vtable. Drift here is quieter and worse —
# every generated tree on disk keeps stamping the old number, so a runtime that
# can no longer run them accepts them all.
#
# So the surface generated code names is EXTRACTED (from the codegen packs AND
# the emitter's own format strings) and stamped beside the integer. The hash is
# evidence; the token stays an integer, because a reader must be able to order
# two of them. Buildless — pure source analysis, ~0.3 s.
[private]
codegen-version-surface:
    @python3 scripts/check-codegen-version-surface.py

# phase-400 — the config census, and the ratchet on it. The ladder knob count
# is the number every wave gate is stated against; it was unmeasurable until
# this existed, because the phase doc recorded a table and no method.
config-knob-census:
    @python3 scripts/check/config-knob-census.py --check

# phase-412 — a knob has two ends. Every name the env references, `.env.example`,
# a fixture row or a leaf `[env]` claims can be SET must be READ by something
# (issue 1181: a renamed knob stayed documented, and a fixture built with it);
# every build-script knob and Zephyr-C default must have a PRODUCER (the tier
# pool's two defines were named by diagnostics nothing could set). Buildless.
knob-ends:
    @python3 scripts/check/check-knob-ends.py

# phase-569 W2c (RFC-0133 D2) — the configuration reference is COMMITTED,
# generated from `nros knob list --json`. Three comparisons: the registry's
# public rows (read from the TOML, no CLI needed) against the page's knobs;
# the page against a fresh render from this checkout's CLI (NOT VERIFIED when
# the CLI is missing or stale); and every zephyr/Kconfig symbol classified --
# a registry knob's symbol by its row's `class` -- with none dead (issue 0934).
[private]
config-surface:
    @python3 scripts/gen-config-surface.py --check

# The third comparison of the page: against a fresh render from this
# checkout's CLI (`nros knob list`). Its own recipe so the CLI-free halves
# above stay a full verdict in a lane with no CLI (a pristine clone); a
# missing or stale CLI is NOT VERIFIED here.
[private]
[group('needs:cli')]
config-surface-cli:
    @python3 scripts/gen-config-surface.py --check-cli

# phase-581 W16 (RFC-0140 D5, D10) — the book's configuration reference is
# generated from the merged configuration catalog (core's knobs.toml plus every
# in-tree package's nros-knobs.toml), never kept by hand. The page is
# gitignored (every row a pull request adds would regenerate it), so this
# renders it in memory and runs the generator's every-row check: each knob,
# statement and env row of the catalog is on the page, and the board table's
# platform rule is the CLI's. Writes nothing (`book-links` writes the page it
# reads). Buildless.
# guideline: GL-0049
[private]
config-reference:
    @python3 scripts/gen-config-reference.py --check

# issue 0936 — a `just <recipe>` printed in a DOCUMENT must name a recipe that
# exists. `check-just-recipe-refs` covers justfiles and workflows and hands
# documents to `check-doc-refs`, which checks links and paths, not recipe names —
# so a document was the one place an invocation could rot unwatched, while being
# exactly where a reader copies one from.
#
# A RATCHET over `.config/doc-recipe-refs-baseline.txt` (102 known dead
# references), because fixing them is a research task per line and guessing
# would replace a dead command with a wrong one. Buildless: markdown + the
# justfile grammar.
[private]
doc-recipe-refs:
    @python3 scripts/check-doc-recipe-refs.py

# A LIVE document may not cite a commit that does not exist — the prose sibling
# of `ledger-orphan-refs`, which refuses a ledger ROW citing a missing file.
#
# A short hash is invalidated by any rebase of the branch it names, and nobody
# re-reads the prose when that happens: phase-428's sweep doc cited eight
# commits, and six named nothing because five lived on the branch the document
# itself is on. Reads NINE hex characters only — that is this repo's citation
# width (748 of 920 resolve), while 16-char strings are cargo `-C metadata`
# identities that are not commits at all (0 of 40 resolve) and 7-8 char ones are
# mostly not hashes. `archived/` is not scanned: 178 of the 186 dangling
# occurrences are there, and an archived record was true when it was written.
#
# A RATCHET over `.config/doc-commit-citations-baseline.txt`, whose entries
# split into FOREIGN (correct references to a submodule, an upstream project or
# a box tree — never resolvable here) and DEAD (real debt). Buildless, one
# `rev-list` of the default branch for the whole set: a citation resolves only
# when its commit has LANDED, never because this clone fetched a work branch
# (issue 1205). SKIPS on a shallow clone, where a live commit and an unfetched
# one are indistinguishable.
#
# That skip used to be an `echo` and an exit 0, so the lane's "Fast checks
# passed!" spoke for a gate that verified nothing — issue 0650's defect, and
# the same lane as issue 1476's. rc 78 puts it in the skip ledger instead.
[private]
[group('needs:git-history')]
doc-commit-citations:
    #!/usr/bin/env bash
    set -euo pipefail
    rc=0
    out="$(python3 scripts/check-doc-commit-citations.py)" || rc=$?
    if [ "$rc" -eq 78 ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip doc-commit-citations "$out"
        exit 0
    fi
    printf '%s\n' "$out"
    exit "$rc"

# guideline: GL-0099, GL-0101
# phase-523 W4 — every fork the tree carries has a generated delta page
# (docs/reference/forks/) that names the commit the superproject pins. A pin
# moved without `python3 scripts/gen-fork-deltas.py` (which needs `gh`) is red
# here; this half is offline and buildless.
fork-deltas:
    @python3 scripts/check/check-fork-deltas.py

# Issue 2978 -- the ROS-paired XRCE Agent is built from a patch-line BRANCH
# of our fork, so its build stamp names the branch's COMMIT: keyed on the
# branch name, a fix pushed to it never reached an existing build. The
# selftest moves a throwaway remote's branch under an unchanged stamp and
# requires a rebuild. Buildless, ~1 s.
# guideline: GL-0117
xrce-agent-paired-stamp:
    @bash scripts/check/check-xrce-agent-paired-stamp.sh

# Every `docs/{design,issues}/NNNN-*.md` path written anywhere — prose, issue
# frontmatter, or a cmake error message — must resolve. Renumbering on an id
# collision is what breaks these.
doc-refs:
    @bash scripts/check-doc-refs.sh

# guideline: GL-0084
# Issue-id integrity: ids unique across docs/issues/ + archived/, and each
# file's `id:` frontmatter matching its filename. Parallel sessions kept
# picking the same "next free" id — six were duplicated across thirteen files
# before this gate existed, which made every `See 0051-*` pointer ambiguous.
[private]
issue-ids:
    @scripts/ci/issue-ids-check.sh

# phase-552 W1 (RFC-0129 D3) — the diagnostic-code guard the pre-push hook runs:
# its self-test (a clash, an unclaimed number, the founding range, a claimed
# number and an unreachable remote, against scratch repositories; it runs on
# every path), then check (a) on this tree: codes.lock gives no number main's
# lock has under another name. Network-free: the claim half (b) needs the
# remote and runs at push.
[private]
diag-codes:
    @scripts/ci/diag-codes-check.sh --no-remote

# guideline: none -- phase-596 W11f's issue lookup; no guideline states it yet
# The one issue lookup (`scripts/lib/issue_status.py`, phase-596 W11f): every
# gate that asks "is issue N open?" calls it, for an old docs/issues id (through
# docs/issues/MIGRATED.jsonl once it moved) and for a GitHub `issue #N` (through
# the `issues-mirror` branch). Its self-test runs both spellings, a moved issue
# whose file still says open while its GitHub issue is closed, a bare `#N`
# refused as a possible pull request, and an unreadable mirror answering
# NOT VERIFIED rather than either verdict. Hermetic, offline, ~0.1 s.
[private]
issue-resolver:
    @python3 scripts/lib/issue_status.py --self-test

# guideline: GL-0085
# The "Open issues" list in docs/issues/README.md must name EXACTLY the files in
# docs/issues/. The rule is already written in that file's Conventions #3 —
# nothing enforced it, and it drifted twice in two consecutive pulls (#0465,
# #0474): each was archived with a `git mv` while its README row stayed in the
# OPEN spelling, so the index advertised an open issue whose file was gone.
[private]
issue-index:
    # `docs/issues/open.md` is a gitignored ARTIFACT since 2026-09-03, so there
    # is no committed copy to compare against and `--check` has nothing to be
    # stale against. REGENERATE, then verify — which is the stronger order
    # anyway: `check-issue-index.sh` derives the file list INDEPENDENTLY and
    # compares it to the rows, so the two computations still have to agree. What
    # is gone is only the drift class that existed because the list was
    # committed and hand-editable.
    @python3 scripts/gen-issue-index.py
    @bash scripts/check-issue-index.sh

# The api-parity ledger's schema has ONE home (issue 1095). It used to be copied
# into all 17 shards, so a schema change touched 17 files and concurrent PRs
# conflicted in up to 17 paths without disagreeing about anything — the class
# issues 0883/0884 record, one surface over.
[group("checks")]
ledger-doc-single-home:
    @python3 scripts/check-ledger-doc-single-home.py

# guideline: GL-0048
# issue 1085 — a markdown LINK must resolve EXACTLY, where `doc-refs` above is
# deliberately loose.
#
# `doc-refs` accepts a reference whose basename is at the named path OR in that
# series' `archived/` dir, because archiving MOVES a resolved issue and
# retargeting every prose mention would be churn. Right for prose and for a
# cmake error string; wrong for a link, which a reader CLICKS. Swept when this
# landed: 146 dead links in live documents, 123 of them a live doc still
# pointing at where an issue, phase or RFC used to be — with `doc-refs` green
# the whole time.
#
# `book/` has its own gate; `**/archived/**` is a historical record and is
# COUNTED rather than fixed, as a ratchet that may only fall. Code spans are
# stripped first: `T operator[](i)` is C++, not a link.
[private]
markdown-links:
    @python3 scripts/check-markdown-links.py

# The codebase audit's detection nets live in one place, each guideline's
# `nets:` frontmatter (`docs/guidelines/`, RFC-0147 D6), and
# `scripts/audit-nets.py` runs them for the audit. This gate runs every one, so
# a net with a typo fails here instead of reading as "0 hits" during an audit.
# guideline: none -- runs the nets the guidelines own; GL-0001 owns the schema
[private]
audit-nets:
    @python3 scripts/audit-nets.py --check

# RFC-0147 D7.1 (phase-594 W1) -- every guideline file in docs/guidelines/
# parses against the schema: number matches the file, numbers unique (archived
# included), `gate:` names real check recipes or `test:` files or says
# `convention` (an empty list is refused), nets are runnable `git grep`s,
# `source:` RFCs and `incidents:` issues exist, `## Rule` is short. The
# self-test plants each defect first.
# guideline: GL-0001
[private]
guideline-schema:
    @python3 scripts/guidelines.py --check-schema

# RFC-0147 D4 (phase-594 W1) -- the audit checklist is GENERATED from the
# guideline files. A hand edit, or a guideline changed without regenerating,
# is refused here: `python3 scripts/guidelines.py --gen-index` fixes it.
# guideline: none -- freshness of a generated file
[private]
guideline-index:
    @python3 scripts/guidelines.py --check-index

# RFC-0147 D7.2 (phase-594 W6) -- the gate-to-rule direction. Every check
# recipe's comment block carries `# guideline: GL-NNNN[, GL-NNNN]` or
# `# guideline: none -- <reason>`; each named guideline lists the recipe back in
# its `gate:`, and a guideline's `gate:` recipe names it back. The recipes that
# were unlinked on the day this landed sit in config/guideline-gate-baseline.txt,
# which may only shrink (`python3 scripts/guidelines.py --update-gate-baseline`).
# guideline: GL-0001
[private]
guideline-gate-links:
    @python3 scripts/guidelines.py --check-gate-links

# RFC-0147 D7.4 (phase-594 W7) -- a paragraph in CLAUDE.md, AGENTS.md, docs/,
# book-internals/ or .claude/skills/ that shares 3 six-word shingles (or 40%)
# with a guideline's `## Rule`, and neither links the file nor names its GL-
# id, is a restatement. config/guideline-restated-baseline.txt may only shrink.
# guideline: GL-0053
[private]
guideline-restated:
    @python3 scripts/guidelines.py --check-restated

# issue 1103 — a phase SECTION whose declared `**Files:**` all exist while its
# boxes stay open. `check-roadmap-claims` beside this compares a document against
# ITSELF (status text vs box counts, an `**Owns:**` link vs an issue's
# frontmatter); nothing asked whether the work described had ARRIVED. phase-215
# read 20 of 38 boxes while 27 were done — a P1 phase advertising seven finished
# items as available.
#
# SECTION level, not box level, and that was measured rather than assumed: the
# per-box rule ("an unticked box naming a path that exists") catches 2 of those
# 7 and fires on 2 false positives tree-wide, because most boxes name a variable,
# a function, a recipe, or prose. The section rule catches 3 of the 4 relevant
# sections with zero findings on main. Ratcheted; `--write-baseline` to accept.
[private]
roadmap-boxes:
    @python3 scripts/check-roadmap-boxes.py

# phase-419 W2 — an active phase must not contradict its own body. Sibling of
# `roadmap-status`, which asserts a status EXISTS and deliberately stops there
# ("staleness of the CONTENT is a human call"). That is right for supersession
# and wrong for a header that says "nothing landed" over ticked work items —
# the document contradicts ITSELF, and no judgment is involved. Ratcheted;
# the judgment half is phase-419 W3, a report and never a gate.
[private]
roadmap-claims:
    @python3 scripts/check-roadmap-claims.py

# 2026-10-12 -- an open issue and an active phase that name each other do so
# BOTH ways. Measured that day on 167 open issues: 23 links ran issue -> phase
# only and 47 phase -> issue only. An issue may name no active phase at all
# (#1957 archived 36 phases and left their issues standing alone); this checks
# the links that exist, never demands one. No allowlist.
[private]
issue-phase-links:
    @python3 scripts/check-issue-phase-links.py

# 2026-11-13 -- every example platform a list names exists: an `examples/`
# directory, a fixture platform, or a board key in the index. The retired
# `esp32-c3-baremetal` stayed in seven places in `examples/README.md` and in
# three build scripts after its directory went (found by nros 133).
# Buildless, well under a second. No allowlist.
[private]
example-platform-names:
    @python3 scripts/check/check-example-platform-names.py

# phase-464 -- a `PR #1234 (abc1234)` citation must name a commit main can
# reach. Third sibling of `roadmap-status` and `roadmap-claims`: those ask
# whether a status EXISTS and whether it contradicts its own body; this one
# asks whether the EVIDENCE it cites can be opened.
#
# On 2026-09-23 ten citations across six phase docs named pre-squash branch
# commits. The merge queue rebases a PR onto main, so a branch's commit ids do
# not survive it. The expensive case was phase-459 W0 and W5: both footers read
# "PR #1195 (...), in the queue" for a day after #1195 merged, the waves looked
# unstarted from the doc alone, and a session rebuilt work already on main.
#
# Scoped to that one citation spelling on purpose: a wider "any hex token must
# resolve" rule reads differently in a long-lived clone that still holds
# deleted branch objects than in a fresh clone that does not. The same concern
# applies to this gate itself, so a SHALLOW checkout reports its citations as
# unchecked instead of failing them -- CI truncates history, and the first run
# here called 12 of 12 citations missing when all twelve were on main. It has
# teeth where the history exists, which is the pre-push run. Buildless -- git
# and a file read, nothing else.
#
# Issue 1476 -- that first guard covered the wrong negative. A SELF-HOSTED
# runner's workspace persists, so a `--depth=1` fetch leaves earlier tips in
# the object store: the cited commits RESOLVED, the graft cut the path to
# them, and `not an ancestor of HEAD` was printed about three commits on main.
# Tier 2 and the tier-2 nightly both stopped in a documentation gate before
# building anything. So the gate has three outcomes now, and rc 78 is the
# middle one: NOT VERIFIED, recorded in the skip ledger so the lane's closing
# line names it instead of letting "Fast checks passed!" stand for it.
[private]
[group('needs:git-history')]
roadmap-commit-refs:
    #!/usr/bin/env bash
    set -euo pipefail
    rc=0
    out="$(python3 scripts/check/check-roadmap-commit-refs.py)" || rc=$?
    if [ "$rc" -eq 78 ]; then
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip roadmap-commit-refs "$out"
        exit 0
    fi
    printf '%s\n' "$out"
    exit "$rc"

# Every ACTIVE roadmap phase carries a findable status line; a finished one
# belongs in `docs/roadmap/archived/`. A one-off pass does not hold — four
# phases lost theirs within days of `ecc195ed6` doing exactly that.
[private]
roadmap-status:
    @bash scripts/check-roadmap-status.sh

# guideline: GL-0130
# Issue 1110 — the PUBLISHED API docs must still build, on a lane a PR runs.
#
# rustdoc's broken-link lint is deny-level here, and NOTHING on a merge-gating
# path ran rustdoc. `3941b569a` deleted `ClientTrait::is_server_ready` while the
# paragraph beside it still linked to it, so `just book` and every docs deploy
# went red and stayed red for three days — `publish.yml`'s path filter includes
# that crate, so the deploy was failing, not skipping. A SECOND break sat behind
# it (`nros-rmw-zenoh` naming a `record_alloc_ceilings` that never existed),
# invisible because rustdoc stops at the first crate that fails.
#
# Same class as issues 0319 and 0896: a correct check on a path nothing
# traverses. The fix is the path, not the check.
#
# The crate + feature set is `scripts/build/rustdoc-set.sh`, which `just book`
# reads too — one spelling, because a gate documenting a DIFFERENT set from the
# one that deploys is a gate that can be green while the deploy is red.
#
# Not on the fast line: it compiles. That is stated in
# `.config/gate-lane-exempt.txt` and not only here, which is the difference
# between an intent and a mechanism — fast-lane membership is DERIVED (issue
# 1072: a recipe is a fast gate unless it is exempt), so a comment saying "not
# on the fast line" did not make it so. It WAS on the fast line, and on `push`
# to main — where gate.yml does not provision `-sys` sources — `cargo doc`
# reached `zpico-sys`'s build script and died on the absent zenoh-pico:
#
#   zenoh-pico source not provisioned at ".../zpico-sys/zenoh-pico"
#   error: recipe `rustdoc-links` failed with exit code 101
#
# It runs from its OWN pull-request step in gate.yml, which sits after the
# provisioning step — `check-lane-contracts`'s rule is that a lane may only
# resolve artifacts the job itself builds, and that job does.
#
# THREE OUTCOMES, NOT TWO — issue 1138, which is issue 1043 one gate over.
#
# Taking it off the fast line stopped the push lane reporting a red it could
# never satisfy; it did nothing for the gate ITSELF. Run by hand in a checkout
# where the source is absent — every `git worktree` an agent session opens —
# `cargo doc` still reached that build script and still answered "your
# documentation is broken" when the true answer was "I cannot build the docs
# here". Four sessions in one day were stopped by it, none touching Rust: two
# initialised the submodule, two pushed past the hook. A gate whose ordinary
# outcome is a bypass has stopped being a gate.
#
#   FAIL          rustdoc RAN and a link is dead.
#   NOT VERIFIED  a vendored source this doc build needs is absent here, so
#                 rustdoc never ran and nothing was measured either way.
#   OK            rustdoc ran and the published crates document cleanly.
#
# The check must come BEFORE `cargo doc`, because the panic is inside it — a
# precondition cannot be read out of the thing it is a precondition for. The
# table of required sources lives beside the crate list in
# `scripts/build/rustdoc-set.sh`; it records WHY narrowing the feature set
# cannot sidestep `zpico-sys` (the dependency is unconditional, so the build
# script runs whatever features are on).
#
# The narrowing is reported through the SHARED ledger (`nros_check_skip`),
# not by printing on the happy path: the gate harness (nextest,
# `store-success-output = false`) discards the stdout of every gate that exits 0, so a message there is invisible on the lane that
# runs in bulk (issue 0650's shape).
#
# `NROS_RUSTDOC_LINKS_STRICT=1` restores fail-closed, and unlike issue 1043's
# it IS wired to a lane: gate.yml's own `rustdoc-links` step runs after the
# provisioning step, so on that job an absent source is the WORKFLOW's
# regression and must be a red, not a skip.
[group("ci")]
[metadata("tier", "exempt", "`cargo doc` over the deployed crate set; compiles `zpico-sys`, whose build script needs the zenoh-pico source. Its own pull-request step in gate.yml runs it AFTER provisioning")]
rustdoc-links:
    #!/usr/bin/env bash
    set -euo pipefail
    source scripts/build/rustdoc-set.sh
    mapfile -t _missing < <(nros_rustdoc_missing_sources)
    if [ "${#_missing[@]}" -ne 0 ]; then
        _names=()
        for _row in "${_missing[@]}"; do
            IFS='|' read -r _path _name _why <<< "$_row"
            _names+=("$_name")
            echo "rustdoc-links: NOT VERIFIED — vendored source '$_name' is not provisioned here." >&2
            echo "    expected:    $_path inside [source.$_name] (nros locate --why $_name)" >&2
            echo "    needed by:   $_why" >&2
        done
        _list="$(IFS=','; printf '%s' "${_names[*]}")"
        if [ "${NROS_RUSTDOC_LINKS_STRICT:-0}" = "1" ]; then
            echo "rustdoc-links: FAILED — NROS_RUSTDOC_LINKS_STRICT=1 and the source(s) above are absent." >&2
            echo "  This lane DECLARES that it provisions them, so their absence is the lane's" >&2
            echo "  regression and not the author's: see gate.yml's \"Build nros CLI + provision" >&2
            echo "  compile-tier sources\" step, which runs before this gate. Nothing the author" >&2
            echo "  pushes can fix it." >&2
            exit 1
        fi
        if [ -n "${GITHUB_ACTIONS:-}${CI:-}" ]; then
            echo "  In CI: THIS JOB did not provision it, so the doc links were not checked." >&2
            echo "  Nothing you push changes that — the fix belongs in the workflow. A lane that" >&2
            echo "  does provision the source sets NROS_RUSTDOC_LINKS_STRICT=1, which turns this" >&2
            echo "  skip back into a red." >&2
        else
            echo "  Locally: 'nros setup --source zenoh-pico' (or 'git submodule update --init" >&2
            echo "  packages/rmw/zenoh/zpico-sys/zenoh-pico') turns this skip into a verdict." >&2
            echo "  The published crates' doc links are UNCHECKED until you do — this is not a" >&2
            echo "  finding about your tree." >&2
        fi
        # shellcheck source=scripts/build/check-skip.sh
        source scripts/build/check-skip.sh
        nros_check_skip rustdoc-links \
            "vendored source(s) not provisioned: ${_list} — rustdoc never ran, so the ${#NROS_RUSTDOC_CRATES[@]} published crates' doc links were NOT checked"
        exit 0
    fi
    mapfile -t pkgs < <(nros_rustdoc_package_args)
    cargo doc --no-deps --quiet \
        --features "$NROS_RUSTDOC_FEATURES" \
        "${pkgs[@]}"
    echo "rustdoc-links OK — the ${#NROS_RUSTDOC_CRATES[@]} published crates document cleanly."

# guideline: GL-0130
# Issue 1116 / phase-452 W4 — the OTHER scope: every workspace crate documents,
# not just the six the book deploys.
#
# `rustdoc-links` above stays narrow on purpose, because a red there is a
# broken docs deploy and a crate the book does not publish must not be able to
# cause one. This gate is the second scope, and it is where the drift was: 179
# diagnostics and twelve crates that could not document at all, measured
# 2026-09-25, against the "~70, five" issue 1116 recorded three weeks earlier.
# All 179 are fixed, so the gate holds a zero.
#
# Same three outcomes as its sibling (issues 1043 / 1138) and a wider source
# table, because the workspace pass also runs `cyclonedds-sys`'s and
# `nros-rmw-xrce-cffi`'s build scripts. Measured 8.6 s warm.
#
# The negative control runs ON THE NORMAL PATH (phase-428 W6's rule), because
# "every workspace crate documents cleanly" is also what a gate that can never
# fail would print. It proves BOTH halves: that the deny posture reaches a
# crate with no `[lints]` table, and that the derived scope really is wider
# than the deployed set. `--self-test` runs it alone and verbosely.
[group("ci")]
[metadata("tier", "exempt", "`cargo doc` over every workspace crate; runs the cyclonedds/xrce/zenoh-pico build scripts too. Its own pull-request step in gate.yml runs it AFTER provisioning (issue 1116)")]
rustdoc-workspace:
    @bash scripts/check-rustdoc-workspace.sh

# Issue 0937's shape — an issue in `archived/` must SAY it is resolved.
#
# `4f1305788` archived 0937 with an `R100` rename: a 100% similarity move, zero
# content change. The correction its own commit message described had been
# clobbered by a `git checkout origin/main -- <file>`, so the file sat in
# `archived/` for a day reading `status: open` and blaming a cause that had
# been disproved. `c7f2b09a0` restored it, +81/-72.
#
# The rule was CHOSEN by measurement, not taste: "an archive move must not
# delete text" fires on 127 of 668 archive renames (19%), most of them
# legitimate; "the archived content equals an older committed version" fires on
# zero, including 0937, and costs 27 s. A frontmatter that still reads `open`
# is what an R100 rename necessarily leaves behind, and it is one cheap read.
[private]
archived-issue-status:
    @python3 scripts/check-archived-issue-status.py

# User ruling 2026-11-12: the implementation work for each design is tracked by
# phase docs. Every RFC that is not Superseded names, in `implements-tracked-by:`,
# a phase that exists and names it back, or states `implementation: none --
# <reason>`. The RFCs that failed on the day it landed are a baseline that may
# only shrink.
[private]
rfc-phase-tracking:
    @python3 scripts/check-rfc-phase-tracking.py

# User ruling 2026-11-12: a phase doc maintains its progress and acceptance
# status. Every `### W<n>` item carries one `- **Status:**` line (OPEN, DONE
# (<when, PR>), BLOCKED (<what>), DROPPED (<why>)), an archived phase holds no
# OPEN or BLOCKED item, and the unmarked items of the day it landed are a
# per-doc baseline that may only fall.
[private]
phase-item-status:
    @python3 scripts/check-phase-item-status.py

# guideline: GL-0011
# phase-359 W0 — the `std` census ratchet. Buildless (reads sources), so it
# belongs in the fast tier next to the other convention gates.
#
# The campaign to drop `std` from the core crates spans 181 cfg sites and 425
# `std::` paths over nine crates. This freezes those counts per crate and FAILS
# when one goes up — including a crate entering scope that the baseline has
# never seen. Counts going DOWN also "fail", loudly and on purpose: the fix is
# to lower the baseline in the same commit, so progress lands in the diff
# instead of a claim in a message.
[group("ci")]
std-census:
    @python3 scripts/check-std-census.py

# Issue 0989 — `check-doc-refs` validates a PATH (`docs/issues/NNNN-slug.md`);
# this validates the form people actually write in prose (an `issue NNNN`
# mention, or a comma/slash-separated pair of them). It was green while
# CLAUDE.md — loaded into every agent session — cited three ids with no file on
# main.
#
# The examples are PARAPHRASED, not quoted: a literal dead id in this comment is
# a reference like any other and the gate flags it. `check-doc-refs` records
# hitting the same thing.
#
# A RATCHET, not a hard zero: a doc on main can correctly cite an issue whose
# file is still in another open PR, and deleting that citation would be the
# wrong fix. Buildless, milliseconds, self-testing.
prose-issue-refs:
    @python3 scripts/check-prose-issue-refs.py

# Issue 1211 — the `packages/{...}/` layout line in CLAUDE.md and ARCHITECTURE
# section 1 must match `ls packages/`.
#
# Both stated it identically and wrongly, through two directory moves:
# `zpico`/`xrce`/`dds` had collapsed into `packages/rmw/` and `codegen` into
# `packages/cli/`, while `api`, `platform`, `rmw` and `tooling` — every platform
# port and all three language surfaces — appeared in neither. CLAUDE.md's own
# line carried the tell: "run `ls packages/` for the current crate list", i.e.
# the list was known untrustworthy and was patched with an instruction to ignore
# it. A correction with nothing holding it lasts until the next move.
#
# Both directions: a missing directory hides a layer, an extra one sends the
# reader after something that is not there. Buildless, milliseconds, self-testing.
[group("ci")]
package-directories:
    @python3 scripts/check-package-directories.py

# The book's "pin an older release" example (install-options.md) pins the
# release just before the index's `[tool.nros] version`, derived in ONE place,
# scripts/lib/pinned_example.py, which the pinned probe tracks read too. A
# literal pin rotted: it named 0.6.0-nros4 long after the page's sync-less
# steps needed `nros configure` (first shipped in nros7), and the `pinned`
# tracks sat behind an awaits. An index bump now moves the page's two literals
# with it, or this fails naming the version. Buildless, ~0.05 s.
[private]
book-pinned-example:
    @python3 scripts/lib/pinned_example.py --check

# A release's notes are its book page, book/src/migrating/releases/<version>.md,
# published by release-nros.yml as the GitHub release body (user ruling
# 2026-11-15). A missing or empty page is refused, and the workflow reaches
# that refusal on every run, dry runs included, ahead of the build. This gate
# runs the refusal's negative controls and checks that wiring. Buildless, ~0.1 s.
[private]
release-notes:
    @python3 scripts/lib/release_notes.py --gate

# The per-backend source-stamp table (docs/reference/source-timestamps.md,
# RFC-0141 D7) is MEASURED, not read from code: each row cites the test that
# read a stamp back from a built image, or says `not measured` and claims no
# verdict, and every RMW backend has a measured row. The RFC's own line said
# XRCE stamps through the Agent's time sync; the built image delivered 0.
# Buildless, ~0.05 s; self-tests its planted bad rows on each run.
[private]
source-timestamp-table:
    @python3 scripts/check/check-source-timestamp-table.py
