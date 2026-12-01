# Phase 452 — what a new user copies, and what builds it

**CLOSED (2026-11-01).** Every work item except W5 landed (W1–W4, W6–W8), and
the maintainer decided to skip W5's logo work, so W5 closes with no work done
and its issue, [#1141](../../issues/archived/1141-book-visual-identity-favicon-logo-accent-css.md),
closes as `wontfix`. The book keeps mdBook's stock look; a visual identity can
come back as a new phase if anyone wants one.

**Status (2026-10-26). W1–W4, W6 and W7 landed; W5 waits on a logo decision; W8
opened and closed: #2079 and #2085 resolved 2026-10-27, the latter by amending RFC-0085 so in-tree workspaces are copy-out.**
W7's three issues are resolved, plus #2087, found fixing #2045: a standalone
CMake leaf's declared `ros_edition` reached nothing. A copied-out C leaf now
configures by its README's own line, the copied-out mps2 talker builds with
`ros_edition = "jazzy"`, and the px4 bridge's FFI crate builds from outside the
checkout.

**Status (2026-10-25). W1–W4 and W6 landed; W5 waits on a logo decision; W7
opened.** W7 homes three copy-out defects the audit's new GL-0044/C8 items found
(issues 2044–2046): the documented copy-out configure fails, example manifests
pin the ROS edition the declaration owns, and the px4 bridge reaches core by
repository layout.

**Status (2026-10-24). W1–W4 and W6 landed; W5 waits on a logo decision.**
Re-checked against the tree on 2026-10-24: the design still holds. A surface a
user copies is built by a lane: `check-template-copy-out` runs on
`merge_group`, and the scaffold gate on the build lane. Of the homed issues,
1520 is resolved, 1511 is resolved by W6, and 1782 is resolved (2026-10-29: a
copy of `cpp-port-minimal-publisher` builds `zephyr.elf` with `nros build` in
`zephyr/`, and `check-template-copy-out` builds it where Zephyr is installed).

The steps AROUND what a user copies (one `nros setup`, `nros build` for a
board, the platform's own run and flash commands, and a probe per platform
chapter) are [phase-517](phase-517-user-flow-setup-build-flash.md), opened
2026-10-25 from a book-vs-CLI audit.

**Status (2026-09-25). Opened to give five homeless issues one owner. W1, W2, W3
and W4 have LANDED — four issues resolved (1058, 1107, 1108, 1116) and three of
those four boxes turned out to have been closed by other work before anyone
reached them, which is recorded in place rather than dropped. W5 is the only
thing left and it is blocked on a decision, not on effort, and says so.**

## Why this phase exists

Everything a user meets first — the book pages they read, the templates they
copy, the scaffold `nros new` emits, the rustdoc they browse — is authored by us
and built by no lane. Five open issues say so, and none had a phase.

The pattern that makes them one phase rather than five chores is in
[#1107](../../issues/archived/1107-book-teaches-entry-pkg-per-target.md)'s own headline: **a
book page is what a new user copies, so a stale one propagates.** These surfaces
are the only part of the tree where being wrong is *replicated* rather than
merely observed, and they are precisely the part with no compile step:

| issue | the surface | what checks it today |
| --- | --- | --- |
| [#1058](../../issues/archived/1058-scaffold-output-is-grepped-never-built.md) | `nros new` scaffold output | ~30 substring assertions; nothing compiles the result |
| [#1108](../../issues/archived/1108-templates-materialize-dead-entry-pkgs.md) | four copy-out templates | nothing — two declare no `[image.*]`, so `nros build` refuses them outright |
| [#1107](../../issues/archived/1107-book-teaches-entry-pkg-per-target.md) | book pages | nothing — an out-of-tree consumer was scaffolded from the retired shape |
| [#1116](../../issues/archived/1116-rustdoc-diagnostics-outside-the-published-crate-set.md) | rustdoc outside the six published crates | nothing — the issue said ~70 diagnostics and five crates that cannot document; W4 measured 179 and twelve |
| [#1141](../../issues/archived/1141-book-visual-identity-favicon-logo-accent-css.md) | the book's front door | nothing — no favicon, logo or accent CSS |

Three of the five (#1107, #1108, and the consumer scaffolded from them) are one
regression with three faces: phase-383 W9/W10.a retired the per-target entry
package — *an image is a ROW, not a directory* — and retired it across
`examples/workspaces/**`, gated by `check-no-tracked-workspace-roots`. The
templates and the book were outside that gate's reach by construction, so they
still teach the shape `nros build` refuses. That is the
[phase-450](phase-450-gate-reach-narrower-than-its-rule.md) class arriving in
the one place where the output is copied by a stranger.

## The shape, stated once

**A surface a user copies must be built by a lane, not asserted about.** A
substring match answers "did we emit the string we meant to emit", which is a
question about the template and not about the scaffold; a user's first build is
the first compile the emitted code ever gets.

## Work items

Ordered so the two that hand a user a broken tree come first.

### W1 — the templates build

[Issue 1108](../../issues/archived/1108-templates-materialize-dead-entry-pkgs.md). Four
copy-out templates still materialize a `robot_entry` package; two declare no
`[image.*]` at all.

- [x] The four templates carry the `[image.*]` shape `nros build` reads.
      **Closed by other work before this phase started, and the issue's table
      was stale when it was written.** Re-measured 2026-09-20: SIX templates
      declare `[image.*]`, not four of which two were missing it; none tracks a
      root build file; and the `multi-node-workspace/src/robot_entry` the issue
      names is an untracked empty directory, not a materialized package.
      phase-383 W9/W10.a and phase-445 W6 did this. Recording it as done rather
      than quietly dropping it, because a box that was closed elsewhere and a
      box nobody did look identical in a checklist.
- [x] A lane copies each template out and builds it. Copying out is the point —
      a template built in place is not the thing a user gets.
      `scripts/check-template-copy-out.sh`, on the BUILD lane
      (`check::build-serial`) because it really builds: ~10 min per template,
      six templates. The set is DISCOVERED — a template is buildable iff some
      tracked `system.toml` under it declares an `[image.<id>]`, the same
      question `nros build` asks — so it cannot drift from the builder, and the
      templates that declare none are reported as skipped with that reason.
      The copy is `git ls-files` (the TRACKED set, which is what a clone hands
      over) with WORKTREE content, so a contributor tests the edit rather than
      HEAD and a template that has come to depend on an uncommitted file shows
      up as a build failure.

      **It was not green on day one, which is the answer to whether it was
      worth writing.** Its first run found two defects in
      `multi-package-workspace` that every static gate and the colcon-parity
      job had been green over since the template was written:

      1. `<depend>nano-ros</depend>` in two `package.xml` files resolves to
         nothing. `[prereq.nros]` is the key; `nano-ros` with a hyphen is not
         even a legal ROS package name. 122 of the tree's 125 `package.xml`
         omit the client-library dep entirely and 3 declare it — these two were
         outliers AND misspelled. Fixed to `nros`, and the template's third
         package, which declared nothing, made consistent with its siblings.
      2. `pkg_rust_publisher/Cargo.toml` path-depped
         `../../../../../packages/api/nros` — five levels up and out of the
         template. In place that resolves; copied out, cargo reports
         `failed to read <copy-root>/packages/api/nros/Cargo.toml`. Its own
         comment described a `src/nano-ros/` vendored layout the manifest never
         implemented. Now `version = "*"`, resolved through the
         `[patch.crates-io]` block `nros sync` writes — the shape
         `local-msg-package/src/rust_consumer` already used, which is why that
         one survived a copy-out and this one did not.

      The artifact predicate is an ELF the build made, not a path: measured,
      the templates produce three different spellings. rc=0 alone would be
      vacuous, and `--self-test` covers both arms — an unresolvable `<depend>`
      must FAIL, and `is_elf` must accept an ELF and reject a script. That
      second arm exists because the first spelling of `is_elf` compared against
      `\0177ELF` where `od -An -c` emits `177ELF`, so the predicate could never
      return true and every template would have been reported as building
      nothing. The build-arm control never reached it — a self-test whose reach
      was narrower than the rule, inside the phase about exactly that.

### W2 — the scaffold compiles in its own test

[Issue 1058](../../issues/archived/1058-scaffold-output-is-grepped-never-built.md). A
template can name three undeclared types and every test passes.

- [x] Every scaffold variant is COMPILED by its test, not grepped.
      `scripts/check-scaffold-builds.sh`, on `check::build-serial`. All SIX
      variants — three languages the CLI declares, times `--component` and
      project mode — scaffolded and built OUTSIDE the checkout. Outside is
      measured, not stylistic: scaffolding into `<repo>/tmp/` makes
      `find_package(nano_ros)` walk up and resolve the repository's own root,
      which dies on the CLI ownership guard and never reaches the question.
      Discovery is doubled so neither list can drift — the LANGUAGES come from
      `nros new --help`'s own `[possible values: …]`, the BUILD ROAD from what
      the scaffold emits (`Cargo.toml` → cargo, `CMakeLists.txt` → cmake).
      The cargo road runs the scaffold's OWN documented flow (`nros sync` with
      `NROS_REPO_DIR`, then `cargo build`); skipping it reports
      `no matching package named \`nros\``, which reads as the #378 defect and
      is really the harness omitting a step.
- [x] ~~The three undeclared types the issue found are a red before they are a
      fix~~ — **not obtainable, and saying so is the honest answer.** All three
      resolve today: `rclcpp::Result` is `using ::nros::Result;` in
      `result.hpp`, `rclcpp::Timer` is `using Timer = ::nros::Timer;` at
      `timer.hpp:268`, and `rclcpp::Node` became the node type's own home in
      RFC-0089 / phase-427 W7. phase-417's rename was finished correctly after
      issue 1058 was filed, so there is no historical red left to reproduce —
      the negative control reported "this checker cannot fail" twice, once per
      name, before the headers were read. It now breaks a copy with a synthetic
      absent type, which proves the checker can fail without pretending to
      reproduce a defect the tree no longer has.

      **The red the box wanted exists — in Rust.** The gate's first real run
      found the Rust component template built on the `Component*` trait family
      retired 2026-06-03, broken for three and a half months by both its
      documented routes (issue 1412).
      Three undeclared names, same count, same cause, in the language issue
      1058 never examined.
- [x] No compilation inside the test process: this is a build-stage fixture and
      the test consumes the artifact, per CLAUDE.md's rule.
      A GATE, not a test — the issue's own proposed fix ("build at least one
      scaffold variant per language in `check-cli-tests`") would have put a
      cmake and a cargo build inside a test process, which that rule forbids.
      The artifact predicate keys on the SCAFFOLD'S OWN source: the first
      spelling counted any `*.c.o` under `CMakeFiles/`, which readmitted the
      vacuity it was written to remove — `c_project` reported 40 "own"
      artifacts, the example being a GENERATED message TU that compiles
      whatever the template says.

### W3 — the book teaches the shape the tree builds

[Issue 1107](../../issues/archived/1107-book-teaches-entry-pkg-per-target.md). The evidence
that the tree moved is already in the workspaces: none of
`examples/workspaces/{c,cpp,rust,mixed}/` tracks a root build file.

- [x] The pages teaching one Entry package per deploy target are rewritten to
      the row shape.
      **Closed by other work — phase-445 W7 and issue 1304 — and re-measured
      page by page against issue 1107's own table before anything was
      written.** Every page it names now teaches the row shape, and
      `robot_entry` appears nowhere in `book/src/`. Two hits that look like the
      retired shape are not: `workspace-cpp.md`'s `src/native_entry/` is the
      documented `nros materialize` escape hatch, and
      `component-and-entry-pkg.md`'s mention quotes RFC-0065 D4 saying a
      workspace contains none. Recorded as done rather than dropped — the third
      box this phase where the complaint was closed elsewhere while the lane
      that would have caught it was the real gap.
- [x] The `probe=NN` bootstrap mechanism (`just probe bootstrap`) covers at
      least one page that carries the new shape, so the book's own claim is
      executed rather than proofread.
      Coverage already existed — `first-project.md` carries both the new shape
      and `probe=50`/`probe=60`. **What did not exist was execution: `just
      probe` has been there since issue 0204 and NO workflow ran it**
      (`grep -rn "just probe" .github/workflows/` returned nothing). A probe
      nobody runs IS proofreading, so the box was not satisfied by coverage
      alone.
      `.github/workflows/probe.yml` runs both tracks nightly at 08:00 UTC plus
      dispatch, as two jobs rather than one serial `bootstrap` so a failure
      names which front door broke. Verified by extraction that the installed
      track's steps include that page's blocks and assert the build
      configured. `PROBE_BRANCH` comes from `github.ref_name` because
      `actions/checkout` leaves a detached HEAD, which the probe refuses by
      design rather than guessing which tree to test.

W1 and W3 land together or the book and the templates disagree, which is the
state they are in now.

### W4 — rustdoc is clean where the tree is documented, or says where it is not

[Issue 1116](../../issues/archived/1116-rustdoc-diagnostics-outside-the-published-crate-set.md).
`just check rustdoc-links` runs on a pull-request lane for the **deployed** six
crates, deliberately — that scope is what keeps the docs deploy green.
Workspace-wide the issue counted ~70 diagnostics and five crates that
`could not document` at all. **Re-measured before implementing: 179 and
twelve** — see the box below for why both numbers moved and why one of them was
never the number it looked like.

- [x] The five that fail to document, document.
      **There were TWELVE, not five, and the box's premise was measured before
      anything was written.** Issue 1116 counted on 2026-09-06; re-measured
      2026-09-25 with the deployed feature set
      (`cargo doc --no-deps --keep-going --workspace` minus the `embedded-only`
      members) the answer was **179 diagnostics** and **12 crates that could
      not document at all** — `nros-core`, `nros-platform`, `zpico-alloc`,
      `nros-build-helpers`, `nros-serdes`, `nros-log`, `nros-orchestration-ir`,
      `nros-node`, `nros-bridge`, `nros-tests`, `nros-rmw-xrce-cffi`,
      `nros-c`. Three weeks of drift on a surface nothing checked, which is the
      argument for the gate rather than for the cleanup.
      Two numbers worth keeping: the issue's `~70` was taken with NO
      `--features`, which documents LESS code — that same command answers 157
      today (140 errors, 17 warnings) against this one's 179; and its pass
      stopped at the first crate that failed, so "five" was the count cargo
      REACHED, not the count that exists. `--keep-going` is what turns it into
      twelve, and it is the same stop-at-the-first-failure property the
      `rustdoc-links` gate was written about. All twelve document now.
- [x] The remaining diagnostics are either fixed or held by a ratchet that may
      only shrink. A ratchet, not a widened lane: the deployed-set lane exists
      to keep the docs deploy green and must not be made slower or redder for
      crates the book does not publish.
      **Fixed — all 179 — so the gate holds a ZERO and no ratchet was written.**
      A count that may only shrink is a weaker statement than a count that is
      already nothing, and the ratchet was this box's fallback for a remainder
      that no longer exists. Issue 1116 said the same in its own "Doing it"
      section ("a ratchet is the wrong tool here"); the two halves of the
      instruction disagreed and the measurement settles it.
      The deployed lane is UNTOUCHED, per the box: `NROS_RUSTDOC_CRATES` still
      names six crates and `just check rustdoc-links` still answers only for
      them. The workspace pass is a SECOND scope —
      `just check rustdoc-workspace`, `scripts/check-rustdoc-workspace.sh` —
      with its own gate.yml step on the same `compile-smoke` job, which is the
      one lane that provisions every source it needs. 8.6 s warm.
      Three things the work turned up that reading could not:
      * **`RUSTDOCFLAGS=-D warnings` is load-bearing.** Deny comes from
        `[workspace.lints.rust]`, which reaches only crates writing
        `[lints] workspace = true`; `cargo doc` exits 0 over a warning. Without
        the flag the gate would have gone green over the 17 diagnostics the
        board crates carried and over `nros-cargo-profile`'s two ambiguous
        `` [`env`] `` links — which is how those two were found at all.
      * **The source table had to grow.** `rustdoc-set.sh` predicted this
        ("widening means revisiting this table") and it was right: the
        workspace pass runs `cyclonedds-sys`'s and `nros-rmw-xrce-cffi`'s
        build scripts too, so cyclonedds, micro-cdr and micro-xrce-dds-client
        join zenoh-pico. Measured one source at a time; `mbedtls` and `px4-rs`
        are NOT needed and are deliberately not rows.
      * **Most of the 179 were stale prose, not stale links.** `crate::Node`
        after the node type moved, a `run` three board crates still document
        that phase 212.N.7 deleted, a `BoardInit` trait `nros-board-common`
        has not declared since 212.N.1, `RunScope::build_lane` for
        `CiLane::build_lane`, and `nros_executor_register_client` — a C symbol
        named in four places, including the committed cbindgen header, that
        has been `nros_executor_add_client` for some time.
      Negative control, on the NORMAL path: the gate proves it can fail before
      it reports, both halves — that the deny posture reaches a crate with no
      `[lints]` table, and that the derived scope is wider than the deployed
      six (56 more workspace members beyond them). Proven live as well: a broken link injected into
      `nros-board-nuttx` (a crate that does not deny warnings) took the gate
      red, and removing one required source produced NOT VERIFIED, with
      `NROS_RUSTDOC_WORKSPACE_STRICT=1` turning that back into a red.

### W5 — the front door has an identity

[Issue 1141](../../issues/archived/1141-book-visual-identity-favicon-logo-accent-css.md).
What is left of archived phase-188: workstream 188.B, two theming files in
`book/theme/` wired through `[output.html]`.

**Blocked on a decision, not on effort** — it was scoped and deferred pending a
logo decision nobody has made in three and a half months. Naming it here is the
point: it is not in progress, and it will not start itself.

- [x] A logo decision, recorded. CLOSED 2026-11-01: the maintainer skipped the
      logo work.
- [x] Favicon, logo and accent CSS wired; `mdbook build book` still clean.
      CLOSED 2026-11-01, not done (no logo).

### W6 — the entry's escape hatches, smallest first

[Issue 1511](../../issues/archived/1511-no-worked-example-of-entry-customisation.md),
resolved 2026-10-24. Every entry is generated now, so the book has to teach
the user what to do when the generated one is not enough. Its old "Escape
hatch" section showed code that does not compile.

- [x] The maintainer ruled (2026-10-24): a pre-boot step is a declaration, and
      materialising is the last resort, for customisation that replaces the
      macro. RFC-0065 D5 is amended.
- [x] `[image.<id>] before_boot = "<pkg>::<fn>"`, forwarded to
      `nros::main!(before_boot = …)` and called before the board boots, with
      a typed binding and `RuntimeError::BeforeBoot`. RTIC, Embassy and the
      C/C++ roads refuse it.
- [x] A worked example built and run by a lane: `features` image
      `linux_rust_before_boot`, fixture row
      `workspace-features-rust-before-boot`, test
      `workspace_features::rust_before_boot`. Without the key the same image
      prints `before_boot DID NOT run` (measured), so the cell can fail.
- [x] The book teaches the decision: "Customising an entry" in
      `workspace-entry-pkg.md`, the role reference and the CLI reference.

### W7 — a copied-out example builds by its README, from its declaration

Found 2026-10-24/25 measuring checklist GL-0044 (colcon-style self-containment) and
C8 (language-neutral selection). Each item below was reproduced on a copy made
the way a user makes it, not argued from a grep.

- [x] [Issue 2044](../../issues/archived/2044-example-readmes-configure-with-a-retired-root-variable.md)
      — 148 example READMEs, the root README and `_nros_bootstrap`'s refusal
      teach `NROS_REPO_DIR`, which RFC-0103 D6 retired as an input. The C/C++
      configure line FAILS at `find_package(nano_ros)`. One spelling
      (`nros build`, or `-Dnano_ros_ROOT`), and a check whose population
      includes documentation.
      **Done (2026-10-26).** The README generator, the templates, the root and
      examples READMEs and the refusal give `-Dnano_ros_ROOT` (C/C++) and
      `source <root>/activate.sh` (Rust). `check-repo-dir-readers` now reads
      fenced commands in tracked Markdown: 154 findings on main before the
      sweep, 0 after.
- [x] [Issue 2045](../../issues/archived/2045-example-manifests-hand-set-the-ros-edition-feature.md)
      — 41 example manifests hand-set `ros-humble` on `nros`, so declaring
      `ros_edition = "jazzy"` is a compile error. Remove the lowered form;
      `nros sync` refuses a leaf manifest that names a lowered axis feature.
- [x] [Issue 2087](../../issues/archived/2087-standalone-cmake-leaf-ignores-declared-ros-edition.md)
      — found fixing 2045: a standalone CMake leaf's `ros_edition` reached
      nothing, so a declared jazzy built humble silently (codegen AND runtime).
      `nros ws leaf-system` prints it, the reader applies it on both roads and
      refuses a disagreeing `-D`.
- [x] [Issue 2046](../../issues/archived/2046-px4-bridge-ffi-reaches-core-by-repo-path.md)
      — the px4 bridge's FFI crate reaches `nros-serdes` by five `..`; name
      it, and pass the root through the generated patch.

Acceptance: a copied-out C leaf configures by its README's own line; the
copied-out mps2 talker builds with `ros_edition = "jazzy"`; the px4 bridge
builds from outside the checkout.

### W8 — the remaining copy-out shapes (opened 2026-10-26)

Found closing W7. The first item needs a maintainer ruling before any edit.

- [x] [Issue 2085](../../issues/archived/2085-workspace-packages-path-dep-nros-by-repo-layout.md)
      — all 24 example workspace packages that depend on `nros` reach it by
      `../../../../../packages/api/nros`, so a copied workspace fails at
      `nros sync`. RFC-0085 ruled in-tree workspaces "not portable by
      construction"; reversing that is the ruling. Then name it by version
      and gate the path. **Done (2026-10-27):** ruled copy-out (RFC-0085
      amended, RFC-0026 extended); all 24 name `nros` by version;
      `check-example-path-deps` refuses the next one. Copies of `launch`,
      `rust` and `features` sync and build.
- [x] [Issue 2079](../../issues/archived/2079-scaffold-emits-unmigrated-rust-leaf-pinning-the-edition.md)
      — `nros new` emits an unmigrated Rust leaf (board crate by hand, edition
      pinned in the manifest, none in `system.toml`). Emit the selection-road
      shape the examples have. **Done (2026-10-27):** linux and baremetal
      scaffolds take the selection package and state the edition in
      `system.toml`; both build at humble and jazzy, and editing the
      declaration moves `nros-node`.

## Acceptance for the phase

* Every copy-out template and every scaffold variant is built by a lane, from a
  copy made the way a user makes it.
* No book page teaches a shape `nros build` refuses, checked by building one.

## Non-goals

* The workspace examples themselves — phase-383 W10.a already retired the shape
  there and `check-no-tracked-workspace-roots` holds it. This phase is the
  surfaces that gate could not reach.
* Documentation content beyond the shape it teaches. W3 is about the build shape
  being current, not a rewrite of the book.

## Issues homed here (2026-10-13)

| issue | why it belongs here |
| --- | --- |
| [#1511](../../issues/archived/1511-no-worked-example-of-entry-customisation.md) | every entry is generated now, so nothing shows a user the escape hatch: a worked example of customising an entry. From the archived phase-477. **RESOLVED 2026-10-24** by W6. |
| [#1520](../../issues/archived/1520-ambiguity-example-cited-everywhere-was-the-manufactured-one.md) | the `entry =` ambiguity the docs cite was manufactured (issue 1517), so the docs explain a case that no longer exists. From the archived phase-477. **RESOLVED 2026-10-24**: issue 1288 left no `entry =` row in `examples/`; 0085 and the book now say so. |

## Open issues that name this phase

Open issues whose `related:` names this phase (listed 2026-10-12, so the
link runs both ways). Listing one here records the link, not a claim that
this phase will fix it.

- [issue 1453](../../issues/archived/1453-template-copy-out-not-merge-gating.md) — resolved 2026-10-17: `check-template-copy-out` now runs the full set on `merge_group`.

## Issues homed here (2026-10-17)

Homed when every open issue was given a phase. Each issue has a `**Home:**` line pointing here.

| issue | why it belongs here |
| --- | --- |
| [#1782](../../issues/archived/1782-port-template-zephyr-leaf-board-not-in-data.md) | A copy-out template names the generic `zephyr` board, so `check-template-copy-out` cannot derive its build. **Resolved 2026-10-29**: the templates name `mps2-an385-zephyr`, whose package now owns the QEMU Kconfig tail, and the gate builds the copy with `nros build`. |
| [#2140](../../issues/archived/2140-zephyr-byo-template-copy-does-not-build.md) | RESOLVED 2026-10-29. Found by that gate the day it could build Zephyr: a copy of `zephyr-byo/app` did not compile, and once it did, booted onto the TAP driver and crashed. Declares `std_msgs`, carries the NSOS board conf; the gate builds it. |

## Issues homed here (2026-10-25)

| issue | why it belongs here |
| --- | --- |
| [#2044](../../issues/archived/2044-example-readmes-configure-with-a-retired-root-variable.md) | RESOLVED 2026-10-26. The copy-out instructions every example carries configured with a retired variable and failed. W7. |
| [#2045](../../issues/archived/2045-example-manifests-hand-set-the-ros-edition-feature.md) | A copied-out example cannot take the edition its own `system.toml` declares. W7. |
| [#2087](../../issues/archived/2087-standalone-cmake-leaf-ignores-declared-ros-edition.md) | A standalone CMake leaf built humble whatever it declared. Found fixing 2045. W7. |
| [#2085](../../issues/archived/2085-workspace-packages-path-dep-nros-by-repo-layout.md) | RESOLVED 2026-10-27. Workspace packages reached `nros` by repository layout; ruled copy-out, named by version, gated. W8. |
| [#2079](../../issues/archived/2079-scaffold-emits-unmigrated-rust-leaf-pinning-the-edition.md) | RESOLVED 2026-10-27. The Rust scaffold pinned the edition its `system.toml` should own. W8. |
| [#2046](../../issues/archived/2046-px4-bridge-ffi-reaches-core-by-repo-path.md) | A copy-into-PX4 source only builds in place. W7. |
