#!/usr/bin/env python3
"""Phase 379 — how the nano-ros user API differs from the ROS 2 client library it mirrors.

nano-ros claims to be rclc / rclcpp / rclrs in shape, so a ROS 2 developer can
read and write it, and so a ported source file compiles with a build-glue change
rather than a rewrite. RFC-0036 catalogs the divergences that claim permits.

That catalog is PROSE, and prose about an API goes stale silently -- RFC-0036
itself shipped calling the Rust error `RclrsError` when the type had been
`NanoRosError` for months. This tool is the same catalog with a build behind it:
it extracts both surfaces from their actual sources and reports every item that
does not correspond.

    scripts/api-parity.py                 # report all three languages
    scripts/api-parity.py --lang cpp      # one language
    scripts/api-parity.py --show same     # include the matching rows too
    scripts/api-parity.py --suggest-renames   # pair up look-alike unmatched names
    scripts/api-parity.py --include-internal  # do not filter the ROS 2 side to public API
    scripts/api-parity.py --topic pubsub   # one stage, all three languages
    scripts/api-parity.py --by-topic      # what is left, per stage
    scripts/api-parity.py --check         # fail on anything unledgered
    scripts/api-parity.py --check-ported  # ...including the compat-shim surface
    scripts/api-parity.py --check --require-disposition   # RFC-0089's four
    scripts/api-parity.py --refresh       # re-derive the ROS 2 side from source
    scripts/api-parity.py --self-test

# Where the ROS 2 side comes from

Re-derived by `--refresh` from a real installation and CACHED under
`docs/reference/api-surface/`, for the reason `scripts/rmw-api-parity.py` caches
its contract: the comparison must be runnable on a host with no ROS, no rclc
checkout and no rclrs workspace, or it runs on one host and rots everywhere else.

  rclcpp  `/opt/ros/<distro>/include` -- installed headers, parsed by clang.
  rclc    a git checkout of `ros2/rclc` (`--rclc <path>`); it is not part of a
          desktop ROS install, being a micro-ROS package. Compared TOGETHER WITH
          `rcl`, because rclc is a convenience layer and not a whole API: its
          own examples call `rcl_publish`, `rcl_take` and `rcl_*_fini` directly
          (23 `rclc_executor_init` against 6 `rcl_publish` in `rclc_examples`).
          Comparing against rclc alone would score our publish and take entry
          points as inventions when they are the ROS 2 C API doing its job.
  rclrs   a `ros2_rust` workspace checkout (`--rclrs <path>`); not packaged at all.

# Only PUBLIC ROS 2 items are compared

nano-ros aligns to the API a ROS 2 user writes, not to rclcpp's callback type
erasure, rcl's wait-set plumbing, or the generated accessors of
`rcl_interfaces`. `public_surface.py` drops those, keyed on the file each
declaration came from rather than on its name, and the report says how many
each tier removed. `--include-internal` compares everything.

# What a verdict means

`--check` demands that every non-matching row carry a ledger entry, one of:

  divergence  we changed it, and a platform constraint is why. This is the only
              sanctioned reason to differ (see RFC-0036), so the `why` must name
              the constraint -- `no_std`, no exceptions, no allocator, no
              runtime env, single-threaded transport -- not a preference.
  extension   we add it, and an RTOS scenario needs it. ROS 2 has no equivalent.
  declined    ROS 2 has it, we deliberately do not, with the reason.
  gap         ROS 2 has it, we should too, and nobody has done it. A gap is a
              legitimate ledger entry -- the point is that it is WRITTEN DOWN,
              not that it is absent.
  rename      the two names differ and ours is the one that should change. This
              is the campaign's work list: a rename with no platform reason is
              a defect, because the drop-in claim is what it costs.
  their-rename
              the two names differ, the CAPABILITY matches, and THEIRS is the
              outlier: ours is the spelling the broader ROS 2 ecosystem already
              uses. The mirror of `rename`, and the only verdict that says a
              difference is upstream's to close. A row must carry a
              `their_rename` object naming `ours`, the `majority` it agrees
              with (at least one entry citing an upstream: rcl / rclcpp /
              rclrs / rclc / an interface package) and the `outlier`.

The gate is not "no differences". It is "no UNEXPLAINED differences".

# What a DISPOSITION means (RFC-0089, phase-417 W0.b)

A verdict says why WE differ. A disposition says what a PORTING USER GETS:
`adopt`, `adopt-bounded`, `refuse-loud`, `absent`. It is optional today and
validated when present; phase-417 W-M2 is the pass that makes it the default.
See DISPOSITIONS.

`--require-disposition` gates TWO sets, and they are chosen by what the
COMPILER says, not by verdict alphabetics:

  every `declined` row       the name is absent, so a ported file gets
                             `undeclared identifier`. Safe, and already
                             covered before phase-428 W6.
  `divergence` rows whose    the name EXISTS and its shape corresponds, so the
  SHAPE corresponds          ported file compiles and nothing is said. This is
                             the class RFC-0089 was written about, and it was
                             outside the gate by construction until W6.

The second set is a SUBSET of `divergence` on purpose -- see
`same_shaped_divergences` for the measurement and the reason.

It also REJECTS two shapes a disposition can be wrong in (phase-428 Q1):

  a `refuse-loud` row whose  a refusal is a DECLARATION, so its subject must
  key correlates             be on our side. What the user gets here is
  `theirs-only`              `undeclared identifier`, which is `absent`. 130
                             of 144 refuse-loud rows were this on 2026-09-06.
  a `NROS_RCLCPP_REFUSE_*`   the inverse: a refusal that was written and never
  message cited by no row    ledgered. A refusing name correlates `same`, so
                             `--check` stops asking; ~23 live sites had no
                             row. Checked by name, not by parse -- see
                             `unreferenced_refusals` for what that cannot do.

# The C++ lane's surfaces (issue 1020, phase-417 W0.a; amended phase-428)

`rclcpp_compat.hpp` was what a ported file actually reached, so it became a
fourth C++ translation unit with namespace `rclcpp` admitted for it alone. Its
rows answered a DIFFERENT question from the native `nros::` headers' rows, so
they were never merged into one number: every row carries `surface` and
`native_bucket`, and the report prints both summaries when they differ.

phase-428 retired the SPLIT, not the machinery. The shim is gone (one set of
headers, two vocabularies) and the maintainer ruled that `rclcpp::` is the HOME
of our C++ API, so both vocabularies are rooted as OURS — `OUR_CPP_ROOTS` — and
nothing is marked `ported` today. See CPP_TRANSLATION_UNITS and `run_lang`.
"""

import contextlib
import glob
import io
import argparse
import bisect
import json
import os
import re
import subprocess
import sys
import tokenize
import fnmatch
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, os.path.join(HERE, "api_parity"))
sys.path.insert(0, os.path.join(HERE, "lib"))
from gate_scratch import gate_scratch  # noqa: E402  phase-489 W5: a STABLE path, so sccache hits

import correlate  # noqa: E402
import extract_cxx  # noqa: E402
import extract_rust  # noqa: E402
import public_surface  # noqa: E402
import signature_rules  # noqa: E402
import ledger_files  # noqa: E402
import topics  # noqa: E402

SURFACE_DIR = os.path.join(ROOT, "docs", "reference", "api-surface")
LEDGER_DIR = os.path.join(ROOT, "docs", "reference", "api-parity-ledger")

VERDICTS = ("divergence", "extension", "declined", "gap", "rename", "their-rename")

# The upstream EDITION a run compares against. Humble's surfaces were recorded
# from an install and live at `api-surface/<lib>.json`; every later edition is
# recorded from pinned upstream SOURCES by `scripts/gen-upstream-edition.py`
# (Jazzy needs noble, which the jammy box cannot install) and lives at
# `api-surface/<edition>/<lib>.json`, pins in `docs/reference/editions/<ed>/`.
#
# ONE ledger serves every edition. A row about a subject only some editions
# have says so with `"editions": [...]`; outside those editions the row is not
# part of the ledger at all -- neither a match nor an orphan -- so a Jazzy-only
# `gap` cannot read as a stale row under Humble, and a row written against
# Humble cannot silently vanish when Jazzy drops its subject.
EDITIONS = ("humble", "jazzy")
DEFAULT_EDITION = "humble"
EDITION = DEFAULT_EDITION

# `their-rename` is the only verdict that claims the DEFECT IS UPSTREAM'S, so it
# is the only one that can be self-serving. It therefore has to name its
# evidence in a machine-checkable shape rather than in prose a reader has to
# take on trust: which spelling is ours, which ROS 2 spellings ours agrees with,
# and which single upstream spelling is the odd one out. `validate_ledger`
# rejects the verdict without it, and rejects the object without the verdict.
THEIR_RENAME_FIELDS = ("ours", "majority", "outlier")

# At least one `majority` entry must cite an upstream. "our own C and C++ agree"
# is internal consistency, which is a preference -- the whole point of the
# verdict is that ROS 2 ITSELF is on our side.
UPSTREAM_TOKENS = ("rcl", "rclcpp", "rclrs", "rclc", "rcl_interfaces",
                   "action_msgs", "lifecycle_msgs", "rosidl", "rmw", "REP-")

# RFC-0089's four dispositions. A verdict says WHY we differ; a disposition says
# what a PORTING USER GETS, which is the only half a porting user can act on:
#
#   adopt          same name, same observable contract.
#   adopt-bounded  same name and contract, weaker inside an envelope that the
#                  doc comment states. The envelope is part of the API.
#                  The row names WHERE in an `envelope` {file, text}, checked
#                  against the tree (issue 1637, `envelope_findings`).
#   refuse-loud    we cannot have the contract, and the name is common enough
#                  that a user will reach for it -- so the name EXISTS as a
#                  deleted overload or a `static_assert` naming the constraint
#                  and the nano-ros alternative. Never compile and differ.
#   absent         the name does not exist. Correct for rclcpp internals a user
#                  program never names.
#
# OPTIONAL for now, deliberately. Phase-417 W-M2 is the pass that classifies
# every remaining row, and `--require-disposition` is the gate it turns on;
# making it mandatory before that pass runs would fail the tree on rows nobody
# has been asked to classify yet. What IS enforced today is that a disposition,
# if written, is one of these four -- a typo that silently satisfies a future
# gate is the failure a ledger exists to prevent.
#
# WHAT `--require-disposition` REACHES TODAY, re-measured 2026-09-06 AFTER the
# two halves of W6 were merged (they were written independently against the
# same base and neither author saw the other) -- 2686 ledger rows: 890
# divergence, 854 extension, 697 declined, 177 gap, 68 rename:
#
#   697 `declined` rows            all classified (phase-417 W-M2's first pass)
#    33 `divergence` rows whose    phase-428 W6, this file's
#       shape corresponds          `same_shaped_divergences`
#   857 `divergence` rows whose    NOT gated -- the compiler points at the
#       shape does NOT correspond  shape difference, so a ported file does not
#                                  silently differ. Classifying them is the
#                                  rest of W-M2, not a hole in this gate.
#
# The split is by what the COMPILER says, not by verdict alphabetics, and the
# 33 are the ones where it says nothing at all. That count was 18 when this
# gate was written and 33 after the merge, for a reason worth stating: the
# OTHER half of W6 -- the `same:ret` promotion -- authored 20 `divergence`
# rows on subjects that correlate `same`, so they land in exactly this set.
# The two halves compound; they do not overlap.
#
# WHAT IT REJECTS ABOUT A DISPOSITION'S VALUE (phase-428 Q1, 2026-09-06). The
# gate above asks whether a disposition is PRESENT; these two ask whether a
# `refuse-loud` is TRUE, in the one direction each that needs no C++ parse:
#
#   `misdeclared_refusals`    a refuse-loud row on a `theirs-only` key. The
#                             subject is not declared, so nothing refuses and
#                             the user gets `undeclared identifier` -- that is
#                             `absent`. 130 of 144 refuse-loud rows were this
#                             when the field was audited; the count of TRUE
#                             refusals with a row was 3.
#   `unreferenced_refusals`   a `NROS_RCLCPP_REFUSE_*` message no row cites.
#                             The inverse defect: a refusal that was written
#                             and never ledgered, because a refusing name
#                             correlates `same` and `--check` stops asking.
#                             ~23 live sites had no row for a phase.
#   `misdeclared_absences`    an `absent` row on a key OUR side declares
#                             (phase-515 P3). The mirror of the first: the
#                             name now compiles, so the row's reason is
#                             about an API that has since changed. 11 rows
#                             when added, 10 of them correlating `same`.
DISPOSITIONS = ("adopt", "adopt-bounded", "refuse-loud", "absent")

BUCKETS = ("systematic", "arity-only", "differs", "ours-only", "theirs-only")

LANGS = ("c", "cpp", "rust")

# `rclcpp.hpp` is the header a user includes; the action and lifecycle surfaces
# live in sibling packages that a ROS 2 user also includes by name.
RCLCPP_SOURCE = (
    "#include <rclcpp/rclcpp.hpp>\n"
    "#include <rclcpp_action/rclcpp_action.hpp>\n"
    "#include <rclcpp_lifecycle/lifecycle_node.hpp>\n"
)
RCLCPP_NAMESPACES = {"rclcpp", "rclcpp_action", "rclcpp_lifecycle"}

RCLC_SOURCE = (
    "#include <rcl/rcl.h>\n"
    "#include <rcl_action/rcl_action.h>\n"
    "#include <rcl/graph.h>\n"
    "#include <rcl/logging.h>\n"
    "#include <rclc/rclc.h>\n"
    "#include <rclc/executor.h>\n"
    "#include <rclc/action_server.h>\n"
    "#include <rclc/action_client.h>\n"
    "#include <rclc_lifecycle/rclc_lifecycle.h>\n"
    "#include <rclc_parameter/rclc_parameter.h>\n"
)


# --------------------------------------------------------------------------
# our side -- always extracted live, never cached
#
# Caching OUR surface would defeat the tool: the whole point is to notice when
# an edit to our headers moves us away from ROS 2, and a cache would report the
# surface as it was when somebody last remembered to refresh it.
# --------------------------------------------------------------------------


# issue 0818 — the C++ surface is the UNION of three translation units, not
# whatever `nros.hpp` happens to reach.
#
# `nros.hpp` is a curated convenience header. Using it as the definition of "our
# C++ API" silently made every header it omits non-API, and the tool reported
# that silence as agreement:
#
#   * `component_node.hpp` was not included by it at all, so `ComponentNode`,
#     `NodeHandle`, the `bind_*` family and the `create_*_raw` family produced
#     ZERO rows while holding ~half the C++ `create_timer` call sites.
#     EXPIRED 2026-09-07 (phase-427): phase-417 W2.b added an unconditional
#     `#include "nros/component_node.hpp"` at `nros.hpp:62`, so the base TU now
#     reaches all four families on its own. The history stays because it is the
#     reason the union exists; see the `component` entry below for what the
#     separate TU is still FOR now that it no longer supplies anything.
#   * `std_compat.hpp` IS included, but behind `#ifdef NROS_CPP_STD`, which this
#     extractor never defined — so its eleven free functions were invisible.
#     EXPIRED 2026-09-11 (phase-442 W2): that header is DELETED. It was a third
#     orphaned vocabulary — free functions shadowing the `Node` methods a ported
#     file calls — dead in every shipping configuration, and RFC-0096 removed
#     the layer it belonged to. The history stays because the two wrong ledger
#     rows below are the reason the std flavour is extracted at all.
#
# Two wrong ledger rows came out of that in one day: W5 group A renamed
# `make_publisher` -> `create_publisher` against a row recording no collision
# when `nros::create_publisher` already existed in std_compat, and
# `cpp:create_timer` claimed the fix was "ADDING a free function" that had
# existed all along.
#
# The std flavour is extracted SEPARATELY rather than by defining the macro for
# everything, because a `no_std` consumer genuinely does not get those symbols —
# folding them into the base surface would trade one wrong answer for another.
# Items reachable only with the flag are tagged `std_only` so a row can say so.
#
# issue 1020 — and the FOURTH TU is `rclcpp_compat.hpp`, which is issue 0818 one
# level up. The argument the comment above makes for `component_node.hpp` was
# never made for the compat shim, and it is the stronger case: 589 lines whose
# entire purpose is drop-in compatibility, and what a ported file actually
# reaches, because `#include <rclcpp/rclcpp.hpp>` resolves to it through
# the ament surface (`cmake/NanoRosAmentSurface.cmake`, formerly
# `cmake/compat/`). Excluded TWICE until now — the header
# was never included, and everything it declares is in namespace `rclcpp`, which
# the `{"nros"}` filter would have dropped anyway. So the 717 uncovered rclcpp
# rows measured how far the NATIVE `nros::` API is from rclcpp, not how far
# nano-ros is, and that was the headline number.
#
# The per-TU namespace roots USED to double as the surface split: the shim
# admitted `rclcpp` and the native TUs stayed on `nros`, so a native row could
# not silently become a shim row.
#
# phase-428 — THE ROOTS ARE NO LONGER A PROXY FOR THE SURFACE, because the
# maintainer ruled that `rclcpp::` is the HOME of our C++ API and `nros::` is
# the spelling that phases out (RFC-0089 §"Settled: `rclcpp::` is the home").
# Rooting our native surface at `nros` alone therefore measures the DEPRECATED
# half of our own vocabulary: a class we define in `rclcpp::` is extracted only
# by the compat TU, lands `surface: ported`, and its `native_bucket` reads
# `theirs-only` — the tool reporting a name WE ship as a name only ROS 2 has.
# Measured on the node-type merge (phase-427 W4): ~60 members of the merged
# class re-bucket that way, which is why that work kept the class in `nros::`
# with an alias rather than defining it where the design says it belongs. The
# tool is the thing that had to change.
#
# So `OUR_CPP_ROOTS` names the vocabulary we ship, both halves of it, and every
# native TU is rooted there. This widens what counts as OURS; it does NOT widen
# what counts as THEIRS. `theirs` comes from the recorded upstream surface, and
# a name rclcpp declares that our headers do not still produces no record on our
# side and still correlates `theirs-only`. That is the direction the widening
# must not go blind in, and `--self-test` pins both directions -- see the W0.a
# block in `self_test`, and `just check api-parity-ledger` for the lane.
#
# `surface` is the answer to issue 1020's second question — see SURFACE_* below.
NATIVE, PORTED = correlate.NATIVE, correlate.PORTED

# The namespaces OUR C++ headers declare our API in. `nros` is the historical
# spelling; the three `rclcpp*` ones are what the campaign migrates to and what
# a user is meant to write. A namespace listed here is ours WHEREVER our headers
# declare it — the list says nothing whatever about upstream's surface.
OUR_CPP_ROOTS = {"nros", "rclcpp", "rclcpp_action", "rclcpp_lifecycle"}

CPP_TRANSLATION_UNITS = (
    # label, source, extra clang args, namespace roots, marks on every record
    ("base", '#include "rclcpp/rclcpp.hpp"\n', (), OUR_CPP_ROOTS, {}),
    # MEASURED 2026-09-07 (phase-427) to contribute ZERO records: since
    # phase-417 W2.b put the component header in the umbrella, all 84 of this
    # TU's unique records are byte-identical to ones the `base` TU already
    # emitted, so the whole-record de-dup in `ours_cpp` drops every one of them.
    # `ours_cpp` returns the same count with this entry and without it — there
    # are NO duplicate ledger rows, and removing it would change no row today.
    #
    # It is kept deliberately, with its job changed from SUPPLYING the surface
    # to GUARDING it. This TU is the tripwire for issue 0818's actual failure
    # mode: if the umbrella include is ever dropped or wrapped in an `#if`, the
    # base TU silently narrows and a green `--check` reports that silence as
    # agreement, which is exactly what happened before. With this entry present
    # the records keep coming from somewhere and the narrowing shows up as
    # changed rows instead of as nothing at all. It also holds the header to
    # compiling STANDALONE. Cost is one clang run.
    #
    # phase-427 W4 — the header it names was `nros/component_node.hpp`, DELETED
    # with `ComponentNode`. Retargeted to its sibling rather than dropped: the
    # tripwire above is about the UMBRELLA, not about that one file, and
    # `component.hpp` still carries a real `nros::` surface of its own
    # (`bind_subscription`, `create_subscription_raw`, the out-of-line
    # `Node::create_subscription_in` family and the `NROS_*` macros) — including
    # the members that moved off `ComponentNode`. `extract_cxx` RAISES on any
    # clang error, so a row naming a missing header is a hard red rather than a
    # vacuous pass, which is why this had to move in the same commit as the
    # deletion.
    ("component", '#include "rclcpp/detail/component.hpp"\n', (), OUR_CPP_ROOTS, {}),
    ("std", '#include "rclcpp/rclcpp.hpp"\n', ("-DNROS_CPP_STD=1",), OUR_CPP_ROOTS,
     {"std_only": True}),
    # There WAS a fourth TU here, labelled `compat`, and it is GONE — read this
    # before adding one back.
    #
    # It began as `nros/rclcpp_compat.hpp`, a shim declaring the `rclcpp::`
    # names over ours (issue 1020). phase-417 stage 6 step A moved every one of
    # those declarations into the header that owns the concept and deleted the
    # shim, so the TU's source became the umbrella — the same text as `base`,
    # read for a different namespace. Its whole remaining content was the
    # NAMESPACE it admitted.
    #
    # One fact from the deleted block survives its TU: phase-438 W2 made the
    # compat CMake path's own `_nros_compat_apply_force_includes` set
    # `NROS_CPP_STD`, so the porting flavour is measured as it ships.
    #
    # The ruling above takes that content away: `rclcpp` is now in
    # `OUR_CPP_ROOTS`, so the `std` TU — same source, same `-DNROS_CPP_STD=1`,
    # a SUPERSET of the roots — already emits every record `compat` could. Its
    # records de-duplicated away in `ours_cpp` before the `surface` mark was
    # applied, so it stopped contributing at all. MEASURED, not reasoned:
    # `ours_cpp` returned 162 records of which 0 carried `surface: ported`.
    #
    # A translation unit that can never contribute a record is the gate shape
    # this repo has been bitten by — it reads as live and answers nothing — so
    # it is deleted rather than left standing. The `surface` / `native_bucket` /
    # `--check-ported` machinery STAYS: it is language-neutral, it costs
    # nothing, and re-admitting a genuinely separate ported header is one row in
    # this tuple with `{"surface": PORTED}` on it. What has gone is the claim
    # that our two VOCABULARIES are two surfaces, which the ruling retires.
)


# issue 1020, decision 2: TWO surfaces, one lane, one ledger.
#
# "How close is the NATIVE API to rclcpp" and "what does a PORTED FILE hit" are
# different questions with different answers, and the lane answered only the
# first. Merging them silently would answer neither: measured, the shim moves
# five rows OFF a real classification — `Node::create_publisher`,
# `Node::create_subscription` and `spin` go `systematic` -> `same`, `Node::Node`
# and `init` go `arity-only` -> `same` — because `compare` merges the shim's
# overload into the native item's key and `arity_verdict` reports agreement if
# ANY overload pair agrees. The native answer for those rows would simply cease
# to exist.
#
# A separate LANE was the alternative and is worse: it doubles the clang run,
# and it forks the ledger, so a row would need classifying twice and the two
# copies would drift. Instead every row carries `surface` (which of the two it
# is reachable from) and `native_bucket` (what the correlator said before the
# shim was admitted), and the report prints both summaries. One extraction, one
# ledger, two answers.
#
# phase-428: with `rclcpp::` ruled our home namespace there is currently no TU
# marking anything `ported`, so the two answers coincide and the report prints
# one line (`two_surfaces` is false). The distinction is kept as a MECHANISM,
# not as a live measurement — see the note where the `compat` TU used to be.
#
# There was a `SURFACE_NOTE` table here spelling the two marks in prose. It had
# no reader anywhere in the tree and never had one, so it is deleted with the TU
# rather than left to be re-read as documentation of a live split.


def ours_cpp(tmpdir):
    # The de-dup key is the WHOLE RECORD, not its `qual`. `extract` emits one
    # record per DECLARATION -- overloads are separate records that `correlate.
    # flatten` groups afterwards, and a type's record carries its member list --
    # so collapsing on the name alone drops exactly what the extra TUs were
    # added to see. Measured: `nros::spin` lost its `(uint32_t, int32_t)`
    # overload and was reported `differs` against rclcpp when it is
    # `systematic`; `nros::init` lost three of four; `Timer::attach_std_closure`,
    # `GuardCondition::attach_std_closure` and `Seq::to_vector` vanished because
    # their owning type was already seen in the base TU with a shorter member
    # list. That is issue 0818's own failure -- a silently narrowed C++ surface
    # reported as agreement -- one level down.
    seen = set()
    order = []
    for _label, source, extra, roots, marks in CPP_TRANSLATION_UNITS:
        items = extract_cxx.extract(
            source,
            "c++",
            extract_cxx.nros_cpp_include_args() + list(extra),
            roots,
            tmpdir,
        )
        for item in items:
            key = json.dumps(item, sort_keys=True)
            if key in seen:
                continue
            seen.add(key)
            # Marks are applied AFTER the de-dup test, never before: they would
            # otherwise be part of the key, and a record emitted identically by
            # two TUs would stop de-duplicating. `std_only` has always been set
            # here for that reason; `surface` joins it.
            item.update(marks)
            order.append(item)
    return order


def ours_c(tmpdir):
    return extract_cxx.extract(
        # phase-491 -- the parameter server lives at rclc's own include path,
        # outside the `nros/` umbrella, so it is named here.
        '#include "rclc/rclc.h"\n#include "rclc_parameter/rclc_parameter.h"\n',
        "c",
        extract_cxx.nros_c_include_args(),
        {""},
        tmpdir,
        # `rclc_`/`RCLC_` too: nros-c deliberately ships rclc-COMPATIBLE
        # entry points under upstream's exact spelling (`rclc_executor_spin`,
        # `rclc_support_fini`, the whole `rclc_executor_*` family), so a
        # `nros_`-only filter dropped them from OUR surface and every one of
        # them then read as a theirs-only GAP -- 14 of them, for symbols whose
        # names match upstream character for character. Issue 1188.
        prefixes={"nros_", "NROS_", "rclc_", "RCLC_", "rcl_", "RCL_"},
    )


def ours_rust(tmpdir):
    docdir, _ = extract_rust.rustdoc_json(
        os.path.join(ROOT, "packages", "api", "nros"),
        with_deps=True,
        target_dir=os.path.join(tmpdir, "rustdoc-ours"),
        features=extract_rust.NROS_FEATURES,
    )
    docs = extract_rust.Docs(docdir)
    records = extract_rust.surface(docs, docs.crate("nros"), "nros")
    # A re-exported third-party crate (`nros::heapless`) is that crate's API,
    # not ours -- reachable only since issue 1986 let a cross-crate module
    # re-export be walked at all. Counted, so the cut is never silent.
    records, dep = extract_rust.dependency_records(records)
    if dep:
        print("note: %d record(s) declared in a dependency crate excluded from "
              "OUR surface" % len(dep), file=sys.stderr)
    return records


# --------------------------------------------------------------------------
# their side -- cached, re-derivable
# --------------------------------------------------------------------------


def theirs_path(lang, edition=None):
    edition = edition or EDITION
    name = {"c": "rclc", "cpp": "rclcpp", "rust": "rclrs"}[lang] + ".json"
    if edition == DEFAULT_EDITION:
        return os.path.join(SURFACE_DIR, name)
    return os.path.join(SURFACE_DIR, edition, name)


def ledger_for_edition(ledger, edition=None):
    """The rows that are part of the ledger when comparing against `edition`."""
    edition = edition or EDITION
    return {k: v for k, v in ledger.items()
            if not v.get("editions") or edition in v["editions"]}


def load_theirs(lang):
    path = theirs_path(lang)
    if not os.path.exists(path):
        raise SystemExit(
            "no recorded surface at %s.\nRun `scripts/api-parity.py --refresh --lang %s` "
            "on a host that has the source (see this script's docstring; for an "
            "edition other than humble, scripts/gen-upstream-edition.py)." % (path, lang)
        )
    with open(path) as fh:
        return json.load(fh)


def derive_rclcpp(prefix, tmpdir):
    return extract_cxx.extract(
        RCLCPP_SOURCE,
        "c++",
        extract_cxx.ros_include_args(prefix),
        RCLCPP_NAMESPACES,
        tmpdir,
    )


def derive_rclc(prefix, rclc_root, tmpdir):
    inc = extract_cxx.ros_include_args(prefix)
    for pkg in ("rclc", "rclc_lifecycle", "rclc_parameter"):
        inc.append("-I" + os.path.join(rclc_root, pkg, "include"))
    return extract_cxx.extract(
        RCLC_SOURCE, "c", inc, {""}, tmpdir, prefixes={"rclc_", "RCLC_", "rcl_", "RCL_"}
    )


def derive_rclrs(rclrs_root, tmpdir):
    # rclrs's build script picks `rcl_bindings_generated_<distro>.rs` from
    # ROS_DISTRO, and those bindings are re-exported, so the edition is an
    # input to the surface.
    os.environ["ROS_DISTRO"] = EDITION
    docdir, _ = extract_rust.rustdoc_json(
        rclrs_root, with_deps=False, target_dir=os.path.join(tmpdir, "rustdoc-rclrs")
    )
    docs = extract_rust.Docs(docdir)
    return extract_rust.surface(docs, docs.crate("rclrs"), "rclrs")


def provenance(lang, prefix, rclc_root, rclrs_root):
    """Record WHAT a cached surface came from, so a stale one can be spotted.

    Deliberately NOT the local path it was derived from. These files are
    committed, and a checkout directory on the machine that ran `--refresh`
    identifies nothing to anyone else -- it is noise at best and a leaked home
    directory at worst. A distro name, a crate version and a git ref are what
    another host can actually compare against.
    """
    distro = os.path.basename(prefix.rstrip("/")) if EDITION == DEFAULT_EDITION else EDITION
    extra = {}
    if EDITION != DEFAULT_EDITION:
        # A synthetic prefix: name the pins file it was assembled from, and
        # the packages that fell back to the Humble install.
        extra["pins"] = "docs/reference/editions/%s/pins.toml" % EDITION
        fb = os.path.join(prefix, "fallback.txt")
        if os.path.exists(fb):
            extra["fallback_packages"] = len([l for l in open(fb) if l.strip()])
    if lang == "cpp":
        return dict({"package": "rclcpp", "distro": distro}, **extra)
    if lang == "c":
        return dict({
            "package": "rclc+rcl",
            "distro": distro,
            "rclc_ref": _git_describe(rclc_root),
        }, **extra)
    out = {
        "package": "rclrs",
        "version": _cargo_version(rclrs_root),
        "ref": _git_describe(rclrs_root),
    }
    if EDITION != DEFAULT_EDITION:
        out["ros_distro"] = EDITION
    return out


def _git_describe(path):
    try:
        out = subprocess.run(
            ["git", "-C", path, "rev-parse", "HEAD"], capture_output=True, text=True
        )
        return out.stdout.strip() or None
    except OSError:
        return None


def _cargo_version(path):
    manifest = os.path.join(path, "Cargo.toml")
    if not os.path.exists(manifest):
        return None
    for line in open(manifest):
        if line.startswith("version"):
            return line.split("=", 1)[1].strip().strip('"')
    return None


def rows_citing_new_names(ledger, lang, old_quals, new_quals):
    """(key, names) for each `lang` row whose `why` cites a name the refresh ADDS.

    issue 1042. A row that argues from the ABSENCE of something upstream
    ("rclrs ships NO action API") expires when the recorded surface is
    refreshed, with no edit to our tree and nothing in the refreshing diff to
    suggest it. `--refresh` is the one moment someone is looking, so it names
    the rows that mention -- in backticks -- the last segment of a newly
    recorded name. Advisory: it prints, it does not fail; the verdict-vs-bucket
    gate in `--check` is what fails afterwards.
    """
    added = {q.rsplit("::", 1)[-1] for q in (new_quals - old_quals) if q}
    added.discard("")
    out = []
    for lkey, entry in sorted(ledger.items()):
        if not lkey.startswith(lang + ":"):
            continue
        cited = set(re.findall(r"`([A-Za-z_][A-Za-z0-9_]*)", entry.get("why", "")))
        hit = cited & added
        if hit:
            out.append((lkey, hit))
    return out


def scrub_paths(recs, prefix, rclc_root, rclrs_root):
    """Local checkout paths out of a committed surface (see `provenance`).

    The synthetic prefix reads as the install it stands in for
    (`/opt/ros/<edition>`, same `include/<pkg>/<pkg>/` layout, so
    `public_surface.classify` sees what it would see on a real install), and
    the rclc / rclrs checkouts as their repo-relative paths.
    """
    subs = []
    if prefix:
        subs.append((os.path.abspath(prefix), "/opt/ros/" + EDITION))
    if rclc_root:
        subs.append((os.path.abspath(rclc_root), "rclc"))
    if rclrs_root:
        subs.append((os.path.dirname(os.path.abspath(rclrs_root)), ""))
    out = []
    for r in recs:
        h = r.get("header")
        if h:
            for a, b in subs:
                if h.startswith(a + os.sep):
                    h = (b + h[len(a):]).lstrip("/") if not b.startswith("/") else b + h[len(a):]
                    break
            r = dict(r, header=h)
        out.append(r)
    return out


def refresh(langs, prefix, rclc_root, rclrs_root):
    os.makedirs(os.path.dirname(theirs_path("c")), exist_ok=True)
    with tempfile.TemporaryDirectory() as tmpdir:
        for lang in langs:
            if lang == "cpp":
                recs = derive_rclcpp(prefix, tmpdir)
            elif lang == "c":
                if not rclc_root:
                    raise SystemExit("--rclc <path to a ros2/rclc checkout> is required for --lang c")
                recs = derive_rclc(prefix, rclc_root, tmpdir)
            else:
                if not rclrs_root:
                    raise SystemExit("--rclrs <path to the rclrs crate> is required for --lang rust")
                recs = derive_rclrs(rclrs_root, tmpdir)
            if EDITION != DEFAULT_EDITION:
                recs = scrub_paths(recs, prefix, rclc_root, rclrs_root)
            payload = {
                "provenance": provenance(lang, prefix, rclc_root, rclrs_root),
                "records": recs,
            }
            old_quals = set()
            # A first recording of a new edition is compared against the
            # DEFAULT edition's surface: what it ADDS over Humble is what a
            # row's `why` may have argued from the absence of.
            prev = theirs_path(lang)
            if not os.path.exists(prev):
                prev = theirs_path(lang, DEFAULT_EDITION)
            if os.path.exists(prev):
                with open(prev) as fh:
                    old_quals = {r.get("qual", "") for r in json.load(fh)["records"]}
            for key, names in rows_citing_new_names(
                    ledger_for_edition(load_ledger()), lang, old_quals, {r.get("qual", "") for r in recs}):
                print("  may be stale: %s cites %s, which the new surface adds "
                      "(issue 1042)" % (key, ", ".join(sorted(names))))
            with open(theirs_path(lang), "w") as fh:
                json.dump(payload, fh, indent=1, sort_keys=True)
                fh.write("\n")
            print("recorded %d records -> %s" % (len(recs), os.path.relpath(theirs_path(lang), ROOT)))


# --------------------------------------------------------------------------
# ledger
# --------------------------------------------------------------------------


def load_ledger(ledger_dir=None):
    """Every ledger row, merged, minus their documentation.

    `ledger_dir` defaults to the real ledger; the self-test passes a temporary
    directory so a planted row goes through the same loader a real one does.

    ONE FILE PER ROW, under a directory per TOPIC (issue 1091; the layout, and
    every refusal it makes, is `ledger_files`). The split is for CONCURRENCY,
    not taste: in sorted shards, two branches adding adjacent keys conflicted
    with certainty, and a new row in its own new file has no neighbour to
    collide with.

    A topic directory -- `node/`, `pubsub/` -- holds that topic's rows in ALL
    THREE languages. The campaign closes a feature at a time across every
    language, so the topic is what an agent owns and what "complete" is
    asserted about. Sharding by language instead would let C++ pubsub land
    while C pubsub sits unexamined, and the drop-in claim is made per language:
    a feature that works in one is not a feature.

    A row filed in the wrong topic is a real error, not a harmless one -- the
    directory is the topic's inventory, and a `qos` row hiding in `node/` makes
    both stages' counts wrong. Each row carries the directory it was read from
    as `_shard`; `--check` rejects a mismatch (`misfiled_shard`), using the same
    `topics.topic_of` the report groups by, so a shard cannot disagree with the
    taxonomy.
    """
    return ledger_files.load(ledger_dir or LEDGER_DIR)


def misfiled_shard(entry, want):
    """The topic a ledger row was FILED under, when that is not `want`; else None.

    `want` is the report row's own topic (`row_topic`). A row with no `_shard`
    did not come from a topic directory -- a hand-built ledger -- and is not
    judged.
    """
    shard = (entry or {}).get("_shard")
    return shard if shard not in (None, want) else None


def ledger_key(lang, key):
    return "%s:%s" % (lang, key)


def lookup(ledger, lang, key, bucket, buckets_by_key):
    """(entry, inherited) for a row -- a member may inherit its TYPE's verdict.

    `rclcpp::Node` has 49 public methods we do not have. Writing 49 sentences
    that each say "we have no Node" is not a ledger, it is a copy-paste
    exercise, and the fiftieth reader stops reading. So a row on `Node` covers
    `Node::*`.

    The inheritance is conditional, and the condition is the point: it applies
    only when the TYPE is in the SAME bucket as the member. If we have `Node`
    but not `Node::declare_parameter`, the type is `same` and the method is
    `theirs-only` -- a real gap in a type we ship, which is a different
    statement from "we do not have this type" and must be argued on its own.
    An inherited verdict prints with a trailing `*`.
    """
    own = ledger.get(ledger_key(lang, key))
    if own is not None:
        return own, False

    if "::" in key:
        owner = key.rsplit("::", 1)[0]
        if buckets_by_key.get(owner) == bucket:
            inherited = ledger.get(ledger_key(lang, owner))
            if inherited is not None:
                return inherited, True

    # A glob row covers a family. The C surface needs this and the C++/Rust
    # surfaces do not: C names are flat, so `publisher_init` and
    # `publisher_fini` share no owning type for a verdict to descend from, and
    # the entity prefix is the only structure the API has.
    #
    # A glob must DECLARE the bucket it covers, and only matches rows in it.
    # Without that, one `c:action_*` row would silently absorb a gap, an
    # extension and an unexplained signature change alike -- three different
    # claims under one sentence, which is the failure a ledger exists to
    # prevent. Most specific glob wins, so a narrower row can override.
    best = None
    for lkey, entry in ledger.items():
        klang, _, pattern = lkey.partition(":")
        if klang != lang or "*" not in pattern:
            continue
        if entry.get("bucket") != bucket:
            continue
        if not fnmatch.fnmatchcase(key, pattern):
            continue
        if best is None or len(pattern) > len(best[0]):
            best = (pattern, entry)
    if best is not None:
        return best[1], True
    return None, False


def validate_their_rename(key, value):
    """The evidence a `their-rename` row owes, and nobody else may claim.

    Kept separate so the self-test can drive it with rows that are wrong in one
    way each -- a validator exercised only through the good ledger proves the
    good ledger is good and nothing about the validator.
    """
    problems = []
    evidence = value.get("their_rename")
    is_verdict = value.get("verdict") == "their-rename"

    if evidence is None:
        if is_verdict:
            problems.append(
                "ledger %s: verdict `their-rename` needs a `their_rename` object "
                "naming %s" % (key, ", ".join(THEIR_RENAME_FIELDS))
            )
        return problems

    if not is_verdict:
        problems.append(
            "ledger %s: carries `their_rename` evidence under verdict %r -- the "
            "object is the claim that THEIRS is the outlier, so it belongs only "
            "on `their-rename`" % (key, value.get("verdict"))
        )
    if not isinstance(evidence, dict):
        problems.append("ledger %s: `their_rename` must be an object" % key)
        return problems

    for field in THEIR_RENAME_FIELDS:
        if not evidence.get(field):
            problems.append("ledger %s: `their_rename` is missing %r" % (key, field))
    majority = evidence.get("majority")
    if majority is not None and not isinstance(majority, list):
        problems.append("ledger %s: `their_rename.majority` must be a list" % key)
    elif majority:
        if not any(
            isinstance(m, str) and any(t in m for t in UPSTREAM_TOKENS) for m in majority
        ):
            problems.append(
                "ledger %s: `their_rename.majority` cites no upstream (%s) -- our "
                "own languages agreeing is internal consistency, not the ROS 2 "
                "ecosystem" % (key, "/".join(UPSTREAM_TOKENS[:5]))
            )
    return problems


def _validate_provides_targets(entries, surfaces):
    """Every UPSTREAM-shaped `provides` target must resolve in a recorded surface.

    phase-417 stage 6. Two rows carried `provides: ["rclrs::log_trace"]` and
    rclrs's severity family stops at `debug` -- the arrows pointed at nothing.
    They were generated MECHANICALLY as `rclrs::log_<severity>` from the macro
    name, which is the one thing the original `provides` pass avoided: it
    hand-wrote every arrow, and two independent authors rejected ~76% of
    mechanically proposed candidates as noise.

    Only upstream-shaped targets are checked. An arrow may legitimately name one
    of OUR symbols (most do -- 133 of 143), and this file has no view of our
    surface without running the extractors, which would make a cheap structural
    check depend on clang and a nightly rustdoc.
    """
    known = set()
    for payload in surfaces.values():
        for record in payload.get("records", []):
            qual = record.get("qual")
            if qual:
                known.add(qual)
    if not known:
        return []
    # phase-492 — OUR C API is `rcl_`/`rclc_`-spelled too (RFC-0089 amended
    # 2026-10-12), so an `rclc_` arrow is no longer necessarily upstream's. A
    # name our own C headers declare is ours; read them as text (no clang), so
    # this stays the cheap structural check it was.
    ours_c = set()
    # Every tracked header at any depth: since phase-501 the cbindgen aggregate
    # sits at `rclc/detail/nros_generated.h`, which a one-level glob never read.
    tracked = subprocess.run(
        ["git", "-C", ROOT, "ls-files", "--", "packages/api/nros-c/include/*.h"],
        capture_output=True, text=True, check=True).stdout.split()
    for header in sorted(os.path.join(ROOT, p) for p in tracked):
        with open(header, encoding="utf-8", errors="replace") as fh:
            ours_c |= set(re.findall(r"\b(rcl[a-z_]*_[a-z0-9_]+)\b", fh.read()))
    complaints = []
    for key, value in entries.items():
        if key == "_doc" or not isinstance(value, dict):
            continue
        for target in value.get("provides", []) or []:
            upstream = target.startswith(("rclrs::", "rclcpp::", "rcl_", "rclc_"))
            if upstream and target not in known and target not in ours_c:
                complaints.append(
                    "ledger %s: `provides` names %s, which no recorded surface declares. "
                    "An arrow that resolves to nothing reads as a re-map and is one."
                    % (key, target)
                )
    return complaints


def validate_ledger(entries):
    """Structural complaints about ledger rows -- what is checkable with no build.

    Separated from `load_ledger` so the self-test can feed it a bad row. A
    validator that can only be run against the good ledger on disk proves the
    good ledger is good and nothing about the check.

    Deliberately does NOT check that a row sits in the right topic shard. A
    topic is decided by the DECLARING HEADER (see `topics.topic_of`), and a
    ledger row carries no header -- deciding it from the name alone here would
    make the gate disagree with the report for exactly the rows the header was
    introduced to get right. `--check` does that check, where the header is
    known.
    """
    problems = []
    for key, value in sorted(entries.items()):
        if value.get("verdict") not in VERDICTS:
            problems.append("ledger %s: unknown verdict %r" % (key, value.get("verdict")))
        if not value.get("why", "").strip():
            problems.append("ledger %s: empty reason" % key)
        # `disposition` is OPTIONAL (see DISPOSITIONS) -- but a value that is
        # present must be one of the four. An unrecognised one would satisfy
        # `--require-disposition` when W-M2 turns it on while saying nothing,
        # which is the exact shape of the typo'd-verdict failure above.
        if "disposition" in value and value["disposition"] not in DISPOSITIONS:
            problems.append(
                "ledger %s: unknown disposition %r (one of %s)"
                % (key, value.get("disposition"), ", ".join(DISPOSITIONS))
            )
        for marker in ORPHAN_MARKERS:
            if marker in value and not (isinstance(value[marker], str)
                                        and value[marker].strip()):
                problems.append(
                    "ledger %s: `%s` must be a non-empty reason (issue 1323)" % (key, marker))
        if "editions" in value:
            eds = value["editions"]
            if (not isinstance(eds, list) or not eds
                    or any(e not in EDITIONS for e in eds)):
                problems.append(
                    "ledger %s: `editions` must be a non-empty list drawn from %s"
                    % (key, ", ".join(EDITIONS)))
            elif sorted(set(eds)) == sorted(EDITIONS):
                problems.append(
                    "ledger %s: `editions` lists every edition -- drop the field" % key)
        problems.extend(validate_their_rename(key, value))
        problems.extend(validate_owed(key, value))
        problems.extend(validate_envelope(key, value))
        pattern = key.partition(":")[2]
        if "*" in pattern and value.get("bucket") not in BUCKETS:
            problems.append(
                "ledger %s: a glob row must declare the bucket it covers (one of %s)"
                % (key, ", ".join(BUCKETS))
            )
        lang = key.split(":", 1)[0]
        if lang not in LANGS:
            problems.append("ledger %s: unknown language %r" % (key, lang))

        if "_shard" in value and value["_shard"] not in topics.NAMES:
            problems.append(
                "ledger %s: %s is not a topic; shards are named for one of %s"
                % (key, value.get("_file", "?"), ", ".join(topics.NAMES))
            )
    return problems


def undisposed(entries):
    """`declined` rows that do not say what a porting user GETS.

    RFC-0089's consequence for RFC-0036: a `declined` verdict with no
    disposition does not say whether a ported program gets a compile error or a
    surprise, and that is the only thing a porting user needs to know.

    Reached only through `--require-disposition`, which opts in early so the
    classification pass can gate itself as it goes rather than in one flip at
    the end. Making a disposition mandatory on EVERY row is still phase-417
    W-M2's; a field required before anyone has been asked to write it breaks
    whoever is mid-edit on the correction track (issues 1012, 1022).

    This half covers `declined` only. The `divergence` half -- the rows where
    the compiler says nothing -- is `same_shaped_divergences`, and it needs the
    correlator's buckets, which is why it lives in `report` rather than here.
    """
    return sorted(
        key for key, value in entries.items()
        if value.get("verdict") == "declined" and not value.get("disposition")
    )


def kinds_never_correspond(row):
    """True when one side is an ENUM and the other a struct-like TYPE.

    The correlator files a type against a type by NAME, so `same` there means
    "both sides declare it", not "the shapes agree". For most pairs that is
    fine -- rclrs's `X` is an `Arc<XState>` alias and ours is one type, and a
    ported file using either compiles the same calls. An enum against a struct
    is different: constructing, matching or reading a field of one fails to
    compile against the other, so the compiler is NOT silent, and
    `same_shaped_divergences` (which exists for the silent case) has nothing to
    ask. Found by issue 1042: rclrs 0.7.0's `GoalStatus` and `CancelResponse`
    are structs where ours are enums.
    """
    kinds = {(row.get(side) or {}).get("kind") for side in ("ours", "theirs")}
    return "enum" in kinds and "type" in kinds


def same_shaped_divergences(ledger, lang, rows):
    """Ledger keys with verdict `divergence` whose SUBJECT correlates `same`.

    The second half of `--require-disposition`, and the one that reaches the
    class RFC-0089 was written about.

    `undisposed` covers `declined` only, and a decline is the SAFE case: the
    name is absent, so a ported file gets `undeclared identifier` and the
    compiler has already told the user everything the disposition would. A
    `divergence` is the opposite -- the name EXISTS and its shape corresponds,
    so the ported file COMPILES, and whether the contract behind it holds is a
    fact no compiler states. That is `PollingSubscription::take()`, and it is
    `ParametersQoS()` at a hundredth of upstream's history depth.

    So why not every `divergence` row? Because there are 890 of them (measured
    2026-09-06, after the merge) and requiring a disposition on all at once
    would fail the tree the day it landed, which this file's own `DISPOSITIONS`
    comment calls "how a gate gets switched off". The subset chosen is the one
    where the compiler is silent BY DEFINITION rather than by luck: if the
    correlator puts our shape and upstream's in the same bucket, then the names
    and arities agree and nothing about the difference reaches the user at
    compile time. A `divergence` in any other bucket has a shape difference the
    compiler can point at, which is the mechanical edit RFC-0089 asks for; the
    disposition is worth having there too, and it is the rest of W-M2's pass,
    not this gate. Measured, that subset is 33 ledger keys against 890 -- small
    enough to author, and the only ones where authoring is the ONLY way the
    user finds out.

    A `same` row whose RETURN TYPE differs is in this set, deliberately: the
    `_ret_of` fix gives it a `ret_differs` marker and `gate_rows` a separate
    `same:ret` verdict, but its BUCKET is still `same`, because a discarded
    result compiles exactly as silently as a changed contract does. The two
    halves of W6 landed independently and compound here -- the `same:ret`
    promotion authored 20 `divergence` rows on `same`-bucket subjects, which
    is most of why this set is 33 today and was 18 when the gate was written.

    Keyed on the PORTED-file bucket, not the native one, deliberately. The
    question a disposition answers is what a porting user GETS, and a porting
    user includes `<rclcpp/rclcpp.hpp>` and reaches the compat shim. Keyed on
    the native surface the set is 23 rather than 33, and the ten it drops are
    exactly the shim-only rows -- `SensorDataQoS`, `ServicesQoS`, `Server`,
    `Logger`, `NodeOptions` -- which is the half of the class RFC-0089's
    "shipping" table is made of.

    A member that inherits its type's verdict reports the TYPE's ledger key,
    because that is the row a disposition would be written on.
    """
    buckets = {r["key"]: r.get("bucket") for r in rows if r.get("bucket")}
    out = set()
    for r in rows:
        if r.get("bucket") != "same":
            continue
        if kinds_never_correspond(r):
            continue
        entry, inherited = lookup(ledger, lang, r["key"], "same", buckets)
        if entry is None or entry.get("verdict") != "divergence":
            continue
        if entry.get("disposition"):
            continue
        key = ledger_key(lang, r["key"])
        if inherited or key not in ledger:
            # Find the row that actually answered -- the owning type, or the
            # glob. Identity, not name reconstruction: `lookup` already made
            # the choice and re-deriving it here is how two answers appear.
            key = next((k for k, v in ledger.items() if v is entry), key)
        out.add(key)
    return sorted(out)


def misdeclared_refusals(ledger, lang, rows):
    """`refuse-loud` rows whose subject our side does not DECLARE.

    phase-428 Q1. A refusal is a declaration (RFC-0089 Part I): the name
    exists as a `static_assert` or a deleted overload whose message carries
    the constraint and the alternative. So a refuse-loud subject must appear
    on OUR side of the correlation -- `same`, `ours-only`, `differs`,
    `arity-only`, `systematic` -- and a refuse-loud row whose key correlates
    `theirs-only` is a promise no compiler keeps: the user gets `undeclared
    identifier`, which is `absent`, and the row says a migration diagnostic
    fires. Measured 2026-09-06 before this gate existed: 129 of 144
    refuse-loud rows were exactly that (130 with one key on neither surface),
    against 3 whose refusal was real. Both directions of the field were wrong
    at once, and this is the direction a gate can see.

    Keyed on the PORTED-file bucket, like `same_shaped_divergences`, and for
    the same reason: the refusals live in the `rclcpp::` face a ported file
    reaches, and on the native surface they are `theirs-only` by design.

    Reports the MEMBER key even when the disposition was inherited from its
    type: the type's refusal may be real, and the row to write is the
    member's own `absent`.
    """
    buckets = {r["key"]: r.get("bucket") for r in rows if r.get("bucket")}
    out = set()
    for r in rows:
        if r.get("bucket") != "theirs-only":
            continue
        entry, _inherited = lookup(ledger, lang, r["key"], "theirs-only", buckets)
        if entry is None or entry.get("disposition") != "refuse-loud":
            continue
        out.add(ledger_key(lang, r["key"]))
    return sorted(out)


def misdeclared_absences(ledger, lang, rows):
    """`absent` rows whose subject our side DOES declare.

    phase-515 P3, the mirror of `misdeclared_refusals`. `absent` tells a
    porting user the name does not exist, so the compiler says "no member
    named ...". When the key correlates in a bucket where OUR side declares
    it, that is false: the name compiles, and the row's reason -- written when
    it did not -- now describes a different API. Found on
    `cpp:Parameter::get_value` and `cpp:Parameter::get_parameter_value`, both
    `declined`/`absent` ("C++ does not have ParameterValue") while issue 2056
    had shipped both, correlating `same`; `--check` was green because a row
    exists and nothing asked whether its disposition was still true.

    Only a row's OWN entry counts. An inherited one is the TYPE's verdict and
    is checked on the type's own key.
    """
    out = set()
    for r in rows:
        if r.get("bucket") not in DECLARED_BUCKETS:
            continue
        own = ledger.get(ledger_key(lang, r["key"]))
        if own is None or own.get("disposition") != "absent":
            continue
        out.add("%s  (%s)" % (ledger_key(lang, r["key"]), r["bucket"]))
    return sorted(out)


# issue 1463. What a `gap` on a name we DECLARE must carry -- see SCHEMA.md
# "`owed`" for the meaning, which lives there and only there.
OWED_FIELDS = ("what", "witness")
WITNESS_FIELDS = ("file", "text")

# The buckets in which OUR side declares the subject. A `gap` on any of these
# cannot be closed by the correlator moving the key, because the key already
# corresponds as far as the correlator will ever say; only `theirs-only` can.
DECLARED_BUCKETS = ("same", "systematic", "arity-only", "differs", "ours-only")


def validate_owed(key, value):
    """Structural complaints about a row's `owed` object (issue 1463).

    Shape only -- whether the witness is still in the tree is
    `broken_witnesses`, which reads files. `owed` belongs to `gap` alone: on
    any other verdict it would be a work-queue claim no gate looks at, which
    is the defect this field exists to end.
    """
    if "owed" not in value:
        return []
    owed = value["owed"]
    if value.get("verdict") != "gap":
        return ["ledger %s: `owed` is for a `gap` row only (this is %r)"
                % (key, value.get("verdict"))]
    if not isinstance(owed, dict):
        return ["ledger %s: `owed` must be an object with %s"
                % (key, " and ".join(OWED_FIELDS))]
    problems = []
    if not isinstance(owed.get("what"), str) or not owed["what"].strip():
        problems.append("ledger %s: `owed.what` must say what behaviour is still owed" % key)
    problems.extend(_validate_witness(key, "owed.witness", owed.get("witness")))
    return problems


def _validate_witness(key, label, witness):
    """Shape of a `{file, text}` witness -- ONE spelling for `owed.witness`
    (issue 1463) and `envelope` (issue 1637). `label` is the field path the
    complaint names."""
    if not isinstance(witness, dict):
        return ["ledger %s: `%s` must be an object with %s"
                % (key, label, " and ".join(WITNESS_FIELDS))]
    problems = []
    for field in WITNESS_FIELDS:
        if not isinstance(witness.get(field), str) or not witness[field].strip():
            problems.append("ledger %s: `%s.%s` must be a non-empty string"
                            % (key, label, field))
    path = witness.get("file") or ""
    if isinstance(path, str) and (os.path.isabs(path) or ".." in path.split("/")):
        problems.append("ledger %s: `%s.file` must be repo-relative, inside "
                        "the checkout (got %r)" % (key, label, path))
    return problems


_TRACKED_CACHE = {}


def _tracked_files(root):
    """The files a FRESH CLONE of `root` has, or None when `root` is not a git
    checkout (the self-test's planted tree).

    `os.path.isfile` is not that question: an initialised submodule satisfies
    it, and so does an untracked file, and neither exists in a clone. `git
    ls-files` lists a submodule as its gitlink path only, so a witness inside
    one is refused here -- which is the point.
    """
    if root not in _TRACKED_CACHE:
        try:
            out = subprocess.run(
                ["git", "-C", root, "ls-files", "-z"], check=True,
                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL).stdout
            # A planted tree inside a checkout is NOT that checkout: only trust
            # the listing when `root` is the top of the work tree.
            top = subprocess.run(
                ["git", "-C", root, "rev-parse", "--show-toplevel"], check=True,
                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                text=True).stdout.strip()
            if os.path.realpath(top) != os.path.realpath(root):
                _TRACKED_CACHE[root] = None
            else:
                _TRACKED_CACHE[root] = set(
                    f.decode("utf-8", "replace") for f in out.split(b"\0") if f)
        except (OSError, subprocess.CalledProcessError):
            _TRACKED_CACHE[root] = None
    return _TRACKED_CACHE[root]


def witness_missing(witness, root=ROOT):
    """Why a well-formed `{file, text}` witness does not hold, or None.

    The one reader behind `broken_witnesses` (an `owed` gap) and
    `broken_envelopes` (an `adopt-bounded` envelope). The two fields mean
    opposite things about the FUTURE -- an owed witness is deleted by the fix,
    an envelope must outlive every edit -- but the same thing about NOW: the
    literal the row cites is in a file a clone has, or the row is false.
    """
    rel = witness["file"]
    text = witness["text"]
    tracked = _tracked_files(root)
    if tracked is not None and rel not in tracked:
        path = os.path.join(root, rel)
        if os.path.isfile(path):
            return ("%s is not a tracked file -- a fresh clone does not have it "
                    "(untracked, or inside a submodule)" % rel)
        return "file %s no longer exists" % rel
    path = os.path.join(root, rel)
    if not os.path.isfile(path):
        return "file %s no longer exists" % rel
    with open(path, encoding="utf-8", errors="replace") as fh:
        if text not in fh.read():
            return "text is no longer in %s: %r" % (rel, text)
    return None


def broken_witnesses(entries, root=ROOT):
    """`gap` rows whose `owed.witness` is no longer in the tree.

    A witness is a literal that exists in our tree BECAUSE the behaviour is
    owed -- the refusal text, the fallback, the stub. Doing the work removes
    it, and this is the half of issue 1463 that reaches a gap closed under a
    name we already declared, where the correlator cannot see anything move.

    Needs no build and no correlation, so it runs in `--self-test` (the fast
    line) against the real ledger as well as in `--check`.

    Returns (key, reason) pairs. Shape errors are `validate_owed`'s; a row
    whose `owed` is malformed is skipped here rather than reported twice.
    """
    out = []
    for key, value in sorted(entries.items()):
        if value.get("verdict") != "gap" or validate_owed(key, value):
            continue
        owed = value.get("owed")
        if not owed:
            continue
        reason = witness_missing(owed["witness"], root)
        if reason:
            out.append((key, "witness " + reason))
    return out


def stale_gaps(ledger, lang, rows):
    """`gap` rows on a subject OUR side declares that carry no `owed` witness.

    phase-444 truth pass (2026-09-11), re-scoped by issue 1463 (2026-10-02).
    A `gap` says "ROS 2 has it and we do not", so it is written against a
    `theirs-only` key -- and when someone ships the name, the key moves to a
    bucket where we declare it and the row silently stops being true. Nothing
    asked: a `same` row needs no ledger entry, so `--check` never looks at the
    one it has. Measured before this gate existed: 18 such rows.

    The first version exempted every `gap` that carried a DISPOSITION, because
    phase-428 filed behaviour defects as `gap` on shared names and those are
    true. But every `gap` in the ledger carried one, so its live reach was
    zero (`c:log_severity_t` sat twelve days reading LANDED / FIXED). It was
    also keyed on `same`/`systematic` only, so a `gap` on an `ours-only` key --
    the one `gap` left when 1463 was closed, `rust:init_with_args` -- was out
    of reach for a second, independent reason.

    So the disposition no longer decides anything here. A `gap` on a declared
    subject is either an absence that is no longer absent (delete it), or a
    BEHAVIOUR still owed under a name we ship -- and then it must say what is
    owed and point at the literal in the tree that exists because it is owed
    (`owed`, SCHEMA.md). That witness is the closure signal the correlator
    cannot give for a name it already matches; `broken_witnesses` checks it.

    Keyed on the NATIVE bucket when the row has one: a subject that correlates
    only through the compat shim is not declared on our own surface.
    """
    out = set()
    for r in rows:
        bucket = r.get("native_bucket") or r.get("bucket")
        if bucket not in DECLARED_BUCKETS:
            continue
        entry = ledger.get(ledger_key(lang, r["key"]))
        if entry is None or entry.get("verdict") != "gap":
            continue
        if entry.get("owed"):
            continue
        out.add(ledger_key(lang, r["key"]))
    return sorted(out)


# A row whose key the extraction does not produce must SAY why it is kept
# (issue 1323). Two reasons are legitimate, and each is a string a reader can
# check:
#   `retired`      the name is gone and the row is the record of where it went
#                  (a deprecated alias deleted in a batch, a renamed type);
#   `unextracted`  the thing exists but the extractor cannot see it -- a
#                  macro, a struct field, an enum variant, a derive-provided
#                  method, a row about a CONCEPT rather than one symbol.
ORPHAN_MARKERS = ("retired", "unextracted")


def orphan_rows(ledger, known_by_lang):
    """(key, reason) for every ledger row the extraction no longer backs.

    issue 1323 -- the reverse walk. `--check` walks the DIFFERENCES and asks
    each whether the ledger has a row; nothing walked the LEDGER and asked each
    row whether its subject still exists, so a row survived the deletion of
    the thing it described and kept making a written claim about it.

    `known_by_lang` maps a language to EVERY key the extraction produced, in
    every bucket and on both sides, including the theirs records the public
    surface filter drops: a row is live if its subject exists anywhere, not if
    a `--show` view happens to print it (the issue's own hand-check went wrong
    exactly there). A glob row is live while it matches at least one key.

    Only languages present in `known_by_lang` are judged, so a `--lang` subset
    cannot condemn another language's rows. Both directions of the marker are
    enforced: an unbacked row with no marker fails, and so does a marker on a
    row whose key the extraction DOES produce -- the reason it was kept has
    stopped being true, and a stale exemption absorbs the next real defect.
    """
    out = []
    for lkey, entry in sorted(ledger.items()):
        lang, _, name = lkey.partition(":")
        known = known_by_lang.get(lang)
        if known is None:
            continue
        if "*" in name:
            live = any(fnmatch.fnmatchcase(k, name) for k in known)
        else:
            live = name in known
        marker = next((m for m in ORPHAN_MARKERS if entry.get(m)), None)
        if not live and marker is None:
            out.append((lkey, "names nothing the extraction produced -- delete the row, "
                              "or say why it is kept with `retired` or `unextracted`"))
        elif live and marker is not None:
            out.append((lkey, "is marked `%s`, but the extraction produces it -- drop the "
                              "marker" % marker))
    return out


# The prefixes `correlate.normalize` strips from OUR C names; a rename's `to`
# is written as the shipped symbol, so it is folded the same way before lookup.
_C_OURS_PREFIXES = ("nros_", "NROS_", "rclc_", "RCLC_", "rcl_", "RCL_")


def rename_target_key(lkey, to):
    """The report key a landed rename's `to` names, or None if it names none.

    `to` is written for a reader -- a bare symbol (`nros_service_send_response_raw`),
    a qualified method (`Service::send_response`), a method relative to the
    row's own type (`service_is_ready` on `cpp:Client::server_available`), or a
    whole signature (`rcl_ret_t rclc_..._count(server, size_t *out)`). The
    identifier that is CALLED wins; otherwise the first identifier path.
    """
    lang, _, name = lkey.partition(":")
    called = re.search(r"([A-Za-z_][A-Za-z0-9_]*(?:::[A-Za-z_][A-Za-z0-9_]*)*)\s*\(", to)
    paths = re.findall(r"[A-Za-z_][A-Za-z0-9_]*(?:::[A-Za-z_][A-Za-z0-9_]*)*", to)
    ident = called.group(1) if called else (paths[0] if paths else None)
    if ident is None:
        return None
    if lang == "c":
        for p in _C_OURS_PREFIXES:
            if ident.startswith(p):
                return ident[len(p):]
        return ident
    if "::" not in ident and "::" in name:
        ident = name.rsplit("::", 1)[0] + "::" + ident
    return ident


def dead_rename_targets(ledger, ours_by_lang):
    """(key, reason) for a LANDED rename whose `to` names nothing we ship.

    The orphan walk (issue 1323) asks whether a row's SUBJECT exists, and a
    `retired` marker exempts a rename row whose old name is gone -- correctly,
    since recording where a name went is the row's whole job. Nothing asked
    whether the place it says the name WENT still exists. So when the new name
    was itself renamed later, the row kept pointing a porting user at a symbol
    that is an undeclared-identifier error: `c:service_send_reply_raw` named
    `nros_service_send_response_raw` five weeks after phase-487 W2 made it
    `rclc_polling_service_send_response_raw`, and `cpp:Service::send_reply`
    named `Service::send_response` after phase-456 W5 moved the verb to
    `PollService`. The target must be one of OUR keys: a `to` that only
    upstream declares is not a place our name went.
    """
    out = []
    for lkey, entry in sorted(ledger.items()):
        lang = lkey.partition(":")[0]
        ours = ours_by_lang.get(lang)
        rn = entry.get("rename") if isinstance(entry, dict) else None
        if ours is None or not isinstance(rn, dict) or rn.get("status") != "landed":
            continue
        to = rn.get("to") or ""
        target = rename_target_key(lkey, to)
        if target is None or target not in ours:
            out.append((lkey, "rename `to` (%r -> key %r) names nothing our surface "
                              "produces -- point it at the live name" % (to, target)))
    return out


def contradictory_verdicts(ledger, lang, rows):
    """(key, reason) for a row whose VERDICT cannot coexist with its BUCKET.

    issue 1042. A row saying "ROS 2 has none of this" is a claim about THEIR
    side, and it expires when the recorded surface is refreshed -- with no edit
    to our tree. Nine rows did exactly that when the rclrs pin moved 0.5.1 ->
    0.7.0 and rclrs grew actions: each still read `extension` while its key
    correlated `same`. `--check` asked for a row and found one; the row was
    simply wrong about why.

    The detectable shape is a verdict its bucket rules out:
      * `extension` (we add it, ROS 2 has none) on `same` or `theirs-only`;
      * `declined` (ROS 2 has it, we refuse it) on `ours-only`, unless the
        disposition is `refuse-loud`: a refusal is a DECLARATION on our side
        (RFC-0089), so it legitimately correlates ours-only.
    Only a row's OWN entry is judged; an inherited verdict speaks for its type.
    """
    out = []
    for r in rows:
        entry = ledger.get(ledger_key(lang, r["key"]))
        if entry is None:
            continue
        bucket = r.get("native_bucket") or r.get("bucket")
        verdict = entry.get("verdict")
        if verdict == "extension" and bucket in ("same", "theirs-only"):
            out.append((ledger_key(lang, r["key"]),
                        "says `extension`, but the key correlates `%s` -- upstream has it "
                        "now; re-verdict (`divergence`, `rename`) or delete" % bucket))
        elif (verdict == "declined" and bucket == "ours-only"
              and entry.get("disposition") != "refuse-loud"):
            out.append((ledger_key(lang, r["key"]),
                        "says `declined`, but the key correlates `ours-only` -- we ship "
                        "it; a refusal must say `refuse-loud`"))
    return out


def closed_gap_findings(ledger, per_lang_rows, root=ROOT):
    """The ONE decision `--check` makes about a `gap`: (key, reason) pairs.

    The self-test plants rows through this same function, so the property it
    asserts is the one the gate enforces rather than a sibling of it.
    """
    found = {}
    for lang, rows in per_lang_rows:
        for key in stale_gaps(ledger, lang, rows):
            found.setdefault(key, "declared on our side, and carries no `owed` witness")
    for key, reason in broken_witnesses(ledger, root):
        found.setdefault(key, reason)
    return sorted(found.items())



# issue 1637. Where an `adopt-bounded` row's envelope is WRITTEN -- see
# SCHEMA.md "`envelope`" for the meaning, which lives there and only there.
ENVELOPE_BASELINE = os.path.join(ROOT, ".config", "adopt-bounded-envelope-baseline.txt")


def validate_envelope(key, value):
    """Structural complaints about a row's `envelope` object (issue 1637).

    Shape only, through the same `_validate_witness` as `owed.witness` (issue
    1463) -- one spelling of `{file, text}`, not two. `envelope` belongs to
    `adopt-bounded` alone: it is the one disposition that asserts something
    OUTSIDE the ledger, and on any other row the object would be a claim
    nothing reads.
    """
    if "envelope" not in value:
        return []
    if value.get("disposition") != "adopt-bounded":
        return ["ledger %s: `envelope` is for an `adopt-bounded` row only (this is %r)"
                % (key, value.get("disposition"))]
    return _validate_witness(key, "envelope", value["envelope"])


def broken_envelopes(entries, root=ROOT):
    """`adopt-bounded` rows whose `envelope` text is not in the tree.

    The SAME reader as `broken_witnesses` (`witness_missing`), pointed the
    other way in time: an owed witness is expected to disappear when the work
    lands, an envelope is expected never to. Either way the row is red the
    moment its literal is gone. Malformed envelopes are `validate_envelope`'s
    and are skipped here rather than reported twice.
    """
    out = []
    for key, value in sorted(entries.items()):
        if "envelope" not in value or validate_envelope(key, value):
            continue
        reason = witness_missing(value["envelope"], root)
        if reason:
            out.append((key, "envelope " + reason))
    return out


def read_envelope_baseline(path=None):
    """Ledger keys of `adopt-bounded` rows grandfathered WITHOUT an envelope.

    A RATCHET -- see the file's header. Blank lines and `#` lines skipped.
    """
    keys = set()
    try:
        with open(path or ENVELOPE_BASELINE, encoding="utf8") as fh:
            for line in fh:
                line = line.strip()
                if line and not line.startswith("#"):
                    keys.add(line)
    except FileNotFoundError:
        pass
    return keys


def envelope_findings(ledger, baseline, root=ROOT):
    """The ONE decision about an `adopt-bounded` envelope: (key, reason) pairs.

    Three ways to be red, and the self-test plants each through this same
    function:

      * an `adopt-bounded` row with no `envelope` that the baseline does not
        grandfather -- a NEW unwitnessed claim, which is what the ratchet
        refuses from day one;
      * an `envelope` whose text is no longer in its (tracked) file;
      * a baseline entry that no longer needs to be there -- the row gained an
        envelope, left `adopt-bounded`, or no longer exists. That is what
        makes the baseline only SHRINK: a stale line is an error, so it
        cannot be kept around as headroom for the next unwitnessed row.

    Needs no build and no correlation, so it runs on the fast line
    (`--self-test`, which `--check` also runs first).
    """
    found = {}
    for key, value in sorted(ledger.items()):
        if value.get("disposition") != "adopt-bounded":
            continue
        if "envelope" not in value and key not in baseline:
            found[key] = ("`adopt-bounded` with no `envelope` -- name the {file, text} "
                          "where the envelope is written")
    for key, reason in broken_envelopes(ledger, root):
        found.setdefault(key, reason)
    for key in sorted(baseline):
        value = ledger.get(key)
        if value is None:
            found.setdefault(key, "in the envelope baseline, but no such ledger row "
                                  "-- delete the baseline line")
        elif value.get("disposition") != "adopt-bounded":
            found.setdefault(key, "in the envelope baseline, but no longer "
                                  "`adopt-bounded` -- delete the baseline line")
        elif "envelope" in value:
            found.setdefault(key, "carries an `envelope` AND is in the envelope "
                                  "baseline -- delete the baseline line")
    return sorted(found.items())

# The C++ refusal messages. Every `static_assert(detail::refuse<...>, MSG)`
# names one of these, so the macro list IS the list of refusal concepts, and
# it can be read with a regex where the sites themselves cannot (a site is an
# overload of a working verb, or a variadic template a macro expands to, and
# tying it to a ledger key needs a C++ parse -- see `unreferenced_refusals`).
REFUSAL_MACRO_RE = re.compile(r"^\s*#\s*define\s+(NROS_RCLCPP_REFUSE_[A-Z0-9_]+)\b", re.M)
CPP_INCLUDE_DIR = os.path.join(ROOT, "packages", "api", "nros-cpp", "include")


def refusal_macros(include_dir=CPP_INCLUDE_DIR):
    """Every `NROS_RCLCPP_REFUSE_*` message the C++ headers define."""
    found = set()
    if not os.path.isdir(include_dir):
        return found
    # The whole tree, recursively: since phase-504 the headers live in
    # rclcpp/, rclcpp/detail/, rclcpp_action/ and rclcpp_lifecycle/.
    listed = subprocess.run(
        ["git", "-C", include_dir, "ls-files", "--", "*.hpp", "*.h"],
        capture_output=True, text=True, check=True).stdout.split()
    for name in sorted(listed):
        with open(os.path.join(include_dir, name), encoding="utf-8") as fh:
            found.update(REFUSAL_MACRO_RE.findall(fh.read()))
    return found


def unreferenced_refusals(ledger, macros):
    """Refusal messages no ledger row mentions -- a live refusal the ledger
    does not know about.

    phase-428 Q1, the cheap half of "a refusing declaration whose row is not
    refuse-loud". The full rule needs a C++ parse: the `shared_ptr` callback
    refusal is the third overload of `create_service`, a verb whose row is
    legitimately adopt-bounded, and the throttle refusal is a `detail::`
    template five macros expand to. What CAN be checked without a parser is
    that every refusal CONCEPT -- every `NROS_RCLCPP_REFUSE_*` message -- is
    cited by at least one row's `why`, whatever that row's disposition. That
    is the inverse of `misdeclared_refusals`: it catches a refusal that was
    written and never ledgered, which is how ~23 live sites carried no
    refuse-loud row for a phase (the name refuses, so it correlates `same`,
    so `--check` stops asking).
    """
    cited = set()
    for value in ledger.values():
        why = value.get("why", "")
        for macro in macros:
            if macro in why:
                cited.add(macro)
    return sorted(set(macros) - cited)


# A call-shaped code span in a `why`: `name(args)`, one level of nested
# parentheses allowed in the args. A span with empty args is how the ledger
# NAMES a function (`take_request()`), not how it quotes one, so it is skipped.
QUOTED_CALL_RE = re.compile(r"`([A-Za-z_][\w:]*)\(([^`()]*(?:\([^`()]*\)[^`()]*)*)\)`")


def _quoted_arg_count(args):
    depth = 0
    count = 1
    for ch in args:
        if ch in "(<[{":
            depth += 1
        elif ch in ")>]}":
            depth -= 1
        elif ch == "," and depth == 0:
            count += 1
    return count


def signature_arities(records):
    """name -> set of (min, max) argument counts, over raw extraction records.

    Indexed by the qualified name and every `::` suffix of it, a type's
    members as `<type qual>::<member>` likewise, so a prose quote can name a
    function at whatever depth it likes. A defaulted parameter widens the
    range; a leading Rust `self` widens it by one at the bottom, because prose
    quotes a method both ways (`publish(&self, msg)` and `publish(msg)`).
    """
    index = {}

    def add(qual, params):
        hi = len(params)
        lo = sum(1 for p in params if not p.get("default"))
        spans = {(lo, hi)}
        if params and params[0].get("name") == "self":
            spans.add((lo - 1, hi - 1))
        parts = qual.split("::")
        for i in range(len(parts)):
            index.setdefault("::".join(parts[i:]), set()).update(spans)

    for rec in records:
        qual = rec.get("qual") or rec.get("name") or ""
        if "params" in rec:
            add(qual, rec["params"])
        for member in rec.get("members") or ():
            if "params" in member:
                add(qual + "::" + member["name"], member["params"])
    return index


def misquoted_signatures(ledger, index):
    """Rows whose `why` quotes a call with an argument count no declaration of
    that name accepts, on either side, in any language (phase-515 W0).

    `check-ledger-orphan-refs` checks a cited FILE and issue 1012 a cited
    symbol; neither reads a quoted SIGNATURE, which is how
    `rust:Publisher::publish` kept describing a caller-supplied buffer the API
    had dropped. A name the extraction does not know is not judged -- prose
    legitimately quotes retired names as history, enum variants and macros --
    so this catches a quote that NAMES something real and describes it wrong.
    Only meaningful over every language at once: a C row quotes rclcpp.

    A quote that describes a RETIRED shape on purpose -- "it replaced the old
    `resolve(baked, hosted_env: bool)`" -- is listed verbatim (without the
    backticks) in the row's `retired_quotes`. Tense is what issue 1012 found a
    heuristic cannot read, so the row states it; a listed quote the prose no
    longer contains is itself a finding, or the list would outlive its text.
    """
    findings = []
    for key, value in sorted(ledger.items()):
        why = value.get("why", "")
        retired = set(value.get("retired_quotes") or ())
        for quote in sorted(retired):
            if "`%s`" % quote not in why:
                findings.append((key, "`retired_quotes` lists `%s`, which the `why` no "
                                      "longer quotes; drop it from the list" % quote))
        for match in QUOTED_CALL_RE.finditer(why):
            name, args = match.group(1), match.group(2).strip()
            if not args or "..." in args or "…" in args:
                continue
            if "%s(%s)" % (name, match.group(2)) in retired:
                continue
            spans = index.get(name)
            if not spans:
                continue
            count = _quoted_arg_count(args)
            if not any(lo <= count <= hi for lo, hi in spans):
                accepted = ", ".join(
                    str(lo) if lo == hi else "%d-%d" % (lo, hi) for lo, hi in sorted(spans))
                findings.append((key, "`%s(%s)` passes %d argument(s); `%s` takes %s"
                                 % (name, args, count, name, accepted)))
    return findings


# A backticked span is judged when it is CODE-SHAPED: an identifier or a
# `::` path, optionally after `&`/`*`/`~` and before `(`, `<`, `*` or `{`.
# The leading path is the name. A span such as `nros_executor_*`,
# `nros_client_send_request{,_raw}` or `get_node_` is a PREFIX and must begin
# some live name; one such as `_get_options` is a SUFFIX and must end one.
QUOTED_NAME_RE = re.compile(
    r"`(?:&|\*|::|~)*([A-Za-z_][A-Za-z0-9_]*(?:::~?[A-Za-z_][A-Za-z0-9_]*)*)([*{(<]?)")
KNOWN_NAME_EXTS = (".h", ".hpp", ".c", ".cpp", ".rs", ".py", ".toml", ".cmake", ".json",
                   ".txt", ".just", ".jinja")


CODE_COMMENT_EXTS = (".h", ".hpp", ".c", ".cpp", ".rs")
# String and character literals are matched FIRST, so a `/**` glob or a `//`
# URL inside one does not open a comment: a literal `"/**"` in ros_args.rs
# once swallowed 840 lines of code, hiding every test name below it. A Rust
# raw string (`r"…"`, `r#"…"#`, `br#"…"#`) is its own alternative, ahead of the
# plain one: its quotes are not escaped, so read as plain strings they pair up
# wrongly and a comment below reads as code (#6270's synthetic Cargo.lock did).
CODE_COMMENT_RE = re.compile(
    r"((?<![A-Za-z0-9_])b?r(#*)\".*?\"\2|\"(?:\\.|[^\"\\])*\"|'(?:\\.|[^'\\\n])')"
    r"|//[^\n]*|/\*.*?\*/", re.S)

# A whole-line `#` comment in a recipe, manifest or cmake file. A trailing one
# is left alone: telling it from a `#` inside a string needs that file's lexer.
HASH_COMMENT_LINE_RE = re.compile(r"^[ \t]*#[^\n]*", re.M)


def strip_code_comments(text):
    return CODE_COMMENT_RE.sub(lambda m: m.group(1) or " ", text)


def _python_names(text):
    """NAME tokens only. A string literal is not evidence a name ships, even a
    bare identifier: the checks keep tables of RETIRED spellings
    (`TYPE_SYNONYMS = {"NodeCtx": ...}`), and counting their keys hid every
    row that still called the node handle `NodeCtx`."""
    try:
        return {tok.string for tok in tokenize.generate_tokens(io.StringIO(text).readline)
                if tok.type == tokenize.NAME}
    except (tokenize.TokenError, SyntaxError):
        return set()


# Lists of OTHER projects' names: indexing one would make every entry "ours".
FOREIGN_NAME_LISTS = ("scripts/check/comment-foreign-names.txt",)


def known_identifiers(records, roots=("packages", "examples", "scripts", "just", "cmake",
                                     "docs/reference/api-surface", "docs/reference/editions"),
                      exclude=FOREIGN_NAME_LISTS):
    """Every identifier a ledger row may name as CURRENT: each segment of every
    extracted record (ours and theirs, all languages, both editions) plus every
    identifier token in the tracked sources under `roots` -- macros, crate
    names, internal symbols the extraction does not surface, and the checks
    in `scripts/` a row cites as its evidence included."""
    known = set()
    for rec in records:
        for qual in [rec.get("qual") or rec.get("name") or ""] + [
                m.get("name") or "" for m in rec.get("members") or ()]:
            known.update(qual.split("::"))
    files = subprocess.run(["git", "-C", ROOT, "ls-files", "--", *roots],
                           capture_output=True, text=True, check=True).stdout.split()
    # A test or probe is cited by its file's stem (`ros2_refuse_generic_by_name_probe`).
    known.update(os.path.splitext(os.path.basename(rel))[0] for rel in files)
    for rel in files:
        if not rel.endswith(KNOWN_NAME_EXTS) or rel in exclude:
            continue
        try:
            with open(os.path.join(ROOT, rel), errors="ignore") as fh:
                text = fh.read()
        except OSError:
            continue
        if rel.endswith(CODE_COMMENT_EXTS):
            # A comment that still says `nros_executor_spin_some` is the same
            # stale prose this check exists for, not evidence the name ships.
            text = strip_code_comments(text)
        elif rel.endswith((".just", ".toml", ".cmake", ".txt")):
            text = HASH_COMMENT_LINE_RE.sub(" ", text)
            if rel.endswith(".toml"):
                # A TOML line starting `//` can only sit inside a multi-line
                # string, and the one shape that holds such lines is a code
                # comment carried as data: the board registry's cell table keeps
                # each `matrix::CELLS` cell's comment block (phase-522 W2). It
                # is prose there exactly as it was in matrix.rs.
                text = re.sub(r"(?m)^\s*//.*$", " ", text)
        elif rel.endswith(".py"):
            # NAME tokens only: a docstring or a string literal is prose, and
            # this script's own docstrings quote the retired names it reports.
            known.update(_python_names(text))
            continue
        known.update(re.findall(r"[A-Za-z_][A-Za-z0-9_]*", text))
    return known


# Upstream symbols a row may name although no extracted surface carries them:
# the extraction covers rcl's, rclc's and rcl_action's public headers, and these
# live in rcl headers it does not read (`rcl/remap.h`, `rcl/logging_rosout.h`)
# or in rcl_lifecycle. Each is an upstream fact, not one of ours.
UPSTREAM_NAMES_OUTSIDE_SURFACE = frozenset({
    "rcl_qos_profile_rosout_default",  # rcl/logging_rosout.h
    "rcl_remap_topic_name",            # rcl/remap.h
    "rcl_state_t",                     # rcl_lifecycle/data_types.h
})


# Names outside every surface this check can read, so a row may name them
# without listing them: rcutils (logging, error state, allocator), micro-ROS's
# `rmw_uros_*`, compiler and ABI builtins (`__builtin_*`, `__cxa_*`), ROS
# environment variables, Zephyr kernel calls, and the C++ namespaces of
# libraries and applications that are not ROS client APIs. A name one row
# quotes from such code is listed in that row's `foreign_names`. A ROS interface
# package (`lifecycle_msgs::msg::Transition`) is matched by its `_msgs` root.
EXTERNAL_NAME_PREFIXES = ("rcutils_", "RCUTILS_", "g_rcutils_", "rmw_uros_", "__", "ROS_", "k_",
                          "zvfs_", "zsock_")
EXTERNAL_NAMESPACES = frozenset({"std", "eprosima", "nav2_util"})
C_NAME_PREFIXES = ("rclc_", "rcl_", "nros_")
# A C ledger key drops these (`c:cdr_write_string` is `rclc_cdr_write_string`),
# and its prose follows the key, so an unqualified name resolves through them.
KEY_DROPPED_PREFIXES = ("rclc_", "rcl_", "nros_", "RCLC_", "RCL_", "NROS_")
COMMIT_RE = re.compile(r"[0-9a-f]{7,40}")


def quoted_names(why):
    """The code-shaped names a `why` quotes, as `(name, tail)` pairs, each
    once, in order. A name is judged when it is C-prefixed, a `::` path, or
    could only be an identifier: it holds `_` or a capital, or is called. A
    lone lowercase word (`epoll`, `systematic`) is as likely prose as code, so
    it is not judged; nor is a commit id, an external name, or a path into an
    external namespace."""
    out, seen = [], set()
    for match in quoted_name_matches(why):
        name, tail = match.group(1), match.group(2)
        if (name, tail) in seen:
            continue
        seen.add((name, tail))
        out.append((name, tail))
    return out


def quoted_name_matches(text):
    """Every `QUOTED_NAME_RE` match in `text` that `quoted_names` judges, in
    order and with repeats, so a caller that reports a LINE can have one."""
    for match in QUOTED_NAME_RE.finditer(text):
        name, tail = match.group(1), match.group(2)
        if not tail and text[match.end():match.end() + 1] in (".", "/", "-"):
            continue  # a file or a path (`rclcpp_compat.hpp`), not a symbol
        root = name.split("::", 1)[0]
        if "::" in name:
            if root in EXTERNAL_NAMESPACES or root.endswith("_msgs"):
                continue
        elif not name.startswith(C_NAME_PREFIXES):
            if name.startswith(EXTERNAL_NAME_PREFIXES) or COMMIT_RE.fullmatch(name):
                continue
            if "_" not in name and name.islower() and tail != "(":
                continue
        yield match


class _NameIndex:
    """`known` sorted forwards and backwards, so a prefix and a suffix are each
    a bisection rather than a scan."""

    def __init__(self, known):
        self.known = known
        self.forward = sorted(known)
        self.backward = sorted(k[::-1] for k in known)

    @staticmethod
    def _begins(ordered, stem):
        i = bisect.bisect_left(ordered, stem)
        return i < len(ordered) and ordered[i].startswith(stem)

    def resolves(self, name, tail):
        *heads, last = [seg.lstrip("~") for seg in name.split("::")]
        if any(head not in self.known for head in heads):
            return False
        prefix = tail in ("*", "{") or last.endswith("_")
        suffix = last.startswith("_")
        if suffix:
            stems = [last]
        else:
            stems = [last] + ([] if heads else [p + last for p in KEY_DROPPED_PREFIXES])
        for stem in stems:
            if stem in self.known:
                return True
            if prefix and suffix:
                if any(stem in k for k in self.forward):
                    return True
            elif prefix:
                if self._begins(self.forward, stem):
                    return True
            elif suffix:
                if self._begins(self.backward, stem[::-1]):
                    return True
        return False


def _retired_covers(retired, name):
    return name in retired or any(seg.lstrip("~") in retired for seg in name.split("::"))


def unresolved_names(ledger, known):
    """Rows whose `why` names a symbol that exists nowhere -- neither side's
    extraction nor any tracked source (phase-515 W0.b).

    W0.a's arity check judges only names the extraction knows, so a quote of a
    DELETED function passed it: 100 C-prefixed names in 259 references when this
    was written, most of them the pre-phase-487 `nros_*` polling spellings still
    described as live. The C++ and Rust names followed (phase-515 W0.c): the
    `NodeCtx` the correlator folded onto `Node` in phase-483 still appeared in
    29 rows, some as history and some as the current type. A name that is
    history on purpose ("renamed from `nros_client_init_polling`") is listed in
    the row's `retired_names`, so tense is stated rather than guessed, as for
    `retired_quotes`; listing a path segment (`NodeCtx`) covers every path
    through it. A name from code this check cannot read -- an rcl internal,
    rmw_cyclonedds_cpp, a Nav2 package -- is listed in `foreign_names`. A listed
    name the prose no longer mentions, or one that exists here, is itself a
    finding. A row carrying `retired` records a deleted item and is history
    throughout, so it is not read.
    """
    findings = []
    # A row's own fields (`their_rename`, `retired_quotes`) are the schema, and
    # a row may cite one.
    fields = {field for value in ledger.values() for field in value}
    index = _NameIndex(set(known) | fields)
    for key, value in sorted(ledger.items()):
        why = value.get("why", "")
        names = quoted_names(why)
        mentioned = {n for n, _ in names}
        mentioned |= {seg.lstrip("~") for n, _ in names for seg in n.split("::")}
        retired = set(value.get("retired_names") or ())
        foreign = set(value.get("foreign_names") or ())
        if value.get("retired"):
            # The row records a DELETED item and is kept as its history, so
            # every name in it is read in the past tense.
            continue
        for field, listed in (("retired_names", retired), ("foreign_names", foreign)):
            for name in sorted(listed):
                if name not in mentioned:
                    findings.append((key, "`%s` lists `%s`, which the `why` no longer "
                                          "names; drop it from the list" % (field, name)))
                elif index.resolves(name, ""):
                    findings.append((key, "`%s` lists `%s`, which EXISTS here; drop it "
                                          "from the list" % (field, name)))
        retired |= foreign
        reported = set()
        for name, tail in names:
            if (name in reported or _retired_covers(retired, name)
                    or name in UPSTREAM_NAMES_OUTSIDE_SURFACE or index.resolves(name, tail)):
                continue
            reported.add(name)
            findings.append((key, "`%s` exists nowhere in the tree or either upstream "
                                  "surface; name the live symbol, list it in `retired_names` "
                                  "if the prose means its history, or in `foreign_names` if "
                                  "it is another project's" % name))
    return findings


# --------------------------------------------------------------------------
# report
# --------------------------------------------------------------------------


_OURS_CACHE = {}


def run_lang(lang, tmpdir, include_internal=False):
    """Rows for one language, each annotated with WHICH SURFACE it belongs to.

    Every row gains two fields beyond the correlator's own:

      `surface`        `native`, `ported`, or "" for a row we do not ship at
                       all. It is the OURS item's mark, so a key that both a
                       native header and the compat shim declare reads `native`
                       -- the shim is the second way to reach it, not the only
                       one.
      `native_bucket`  the bucket the correlator assigns with the compat shim's
                       records removed, or None if the key does not exist
                       natively. This is RE-CORRELATED, not derived from the
                       merged rows, because the merge is lossy in both
                       directions: the shim can turn `systematic` into `same`
                       by adding an agreeing overload, and it can turn a
                       `theirs-only` TYPE into `same` and thereby stop its
                       members inheriting that type's ledger verdict.

    The second run is pure Python over ~1200 keys; the expensive half (clang,
    rustdoc) has already happened by then, so two answers cost one extraction.
    """
    # OUR side does not depend on the edition, and it is the expensive half
    # (clang over our headers, rustdoc): extracted once per run, compared
    # against every edition asked for.
    if lang not in _OURS_CACHE:
        _OURS_CACHE[lang] = {"c": ours_c, "cpp": ours_cpp, "rust": ours_rust}[lang](tmpdir)
    ours_records = _OURS_CACHE[lang]
    payload = load_theirs(lang)
    theirs_records = payload["records"]
    removed = {}
    if not include_internal:
        # Filtered at REPORT time, not at --refresh time: the recorded surface
        # stays complete, so tightening or loosening the public-API rule is a
        # code change rather than a re-derivation on a host with ROS installed.
        theirs_records, removed = public_surface.filter_records(theirs_records)
    clang = {"c": "c", "cpp": "c++", "rust": "rust"}[lang]
    theirs = correlate.flatten(theirs_records, clang, "theirs")
    rows = correlate.compare(correlate.flatten(ours_records, clang, "ours"),
                             theirs, clang)

    native_records = [r for r in ours_records if r.get("surface") != PORTED]
    if len(native_records) == len(ours_records):
        native_rows = rows
    else:
        native_rows = correlate.compare(
            correlate.flatten(native_records, clang, "ours"), theirs, clang)
    native = {r["key"]: r["bucket"] for r in native_rows}
    # The DETAIL of the native correlation, not only its bucket. The gate runs
    # on the native surface, and phase-428 W6's `ret_differs` marker lives in
    # `detail` -- reusing the ported row's detail there would gate the native
    # surface on a comparison made against a different set of overloads.
    native_detail = {r["key"]: r.get("detail") for r in native_rows}
    for row in rows:
        item = row.get("ours")
        row["surface"] = (item.get("surface") or NATIVE) if item else ""
        row["native_bucket"] = native.get(row["key"])
        row["native_detail"] = native_detail.get(row["key"])
    return rows, payload.get("provenance", {}), removed


def surface_counts(rows):
    """(ported_counts, native_counts) -- the two answers, side by side.

    A row absent from the native surface contributes to `native` only when it
    still exists there as a `theirs-only` statement about upstream; a shim-only
    `ours-only` row has no native counterpart at all and is simply not counted.
    """
    ported, native = {}, {}
    for r in rows:
        ported[r["bucket"]] = ported.get(r["bucket"], 0) + 1
        nb = r.get("native_bucket")
        if nb:
            native[nb] = native.get(nb, 0) + 1
    return ported, native


def row_topic(row):
    """The stage a report row belongs to.

    Prefers THEIRS's header, because a `theirs-only` row is a statement about
    the ROS 2 surface and that is the surface being carved into stages. Falls
    back to ours, then to the name alone.
    """
    header = ""
    for side in ("theirs", "ours"):
        item = row.get(side)
        if item and item.get("header"):
            header = item["header"]
            break
    return topics.topic_of(row["key"], header)


def by_topic(langs, tmpdir):
    """Per stage, per language, how many DECISIONS are still unledgered.

    A decision, not a row: a member whose type carries the verdict is already
    answered, so counting rows would report the same work several times and make
    a finished stage look unfinished.
    """
    ledger = load_ledger()
    table = {}
    for lang in langs:
        rows, _prov, _removed = run_lang(lang, tmpdir)
        buckets = {r["key"]: r["bucket"] for r in rows}
        for r in rows:
            if r["bucket"] == "same":
                continue
            entry, _inh = lookup(ledger, lang, r["key"], r["bucket"], buckets)
            if entry is not None or r["bucket"] == "systematic":
                continue
            if "::" in r["key"]:
                owner = r["key"].rsplit("::", 1)[0]
                if buckets.get(owner) == r["bucket"]:
                    # Answered by whatever answers its type.
                    continue
            topic = row_topic(r)
            table.setdefault(topic, {}).setdefault(lang, 0)
            table[topic][lang] += 1

    print("\ndecisions still open, by stage (in the order STAGE_ORDER gives):\n")
    print("    %-10s %8s %8s %8s %8s" % ("stage", *langs, "total"))
    grand = 0
    for topic in topics.STAGE_ORDER:
        counts = table.get(topic, {})
        total = sum(counts.values())
        grand += total
        if not total:
            print("    %-10s %8s %8s %8s %8s   done" % (topic, *(
                counts.get(l, 0) for l in langs), total))
            continue
        print("    %-10s %8d %8d %8d %8d" % (
            topic, *(counts.get(l, 0) for l in langs), total))
    print("    %-10s %8s %8s %8s %8d" % ("", "", "", "", grand))
    return 0


def _bucket_line(counts):
    return (
        "same %d   arity-only %d   systematic %d   differs %d   "
        "ours-only %d   theirs-only %d"
        % (
            counts.get("same", 0),
            counts.get("arity-only", 0),
            counts.get("systematic", 0),
            counts.get("differs", 0),
            counts.get("ours-only", 0),
            counts.get("theirs-only", 0),
        )
    )


def gate_rows(ledger, lang, rows, key_bucket="bucket"):
    """Every row that differs and carries no ledger entry, on ONE surface.

    `key_bucket` selects which correlation is being gated: `bucket` is the
    ported-file surface, `native_bucket` the native one. The bucket is not a
    cosmetic choice -- `lookup` inherits a type's verdict only when the member
    sits in the SAME bucket as its type, so the two surfaces genuinely disagree
    about which rows are answered.

    Runs over ALL rows, independently of `--grep` / `--topic` / `--show`. The
    gate used to be collected inside the printing loop, so a filtered report
    silently gated a filtered surface.

    `same` is exempt with ONE exception, added by phase-428 W6's remainder: a
    `same` row whose RETURN TYPE differs. That is RFC-0089 Part I's fourth
    table row -- "return type, where the result is discarded" -- the difference
    the compiler does not point at, so nothing else will say it. W6 left it a
    note rather than a verdict because 135 cpp `same` rows carried no ledger row
    and failing on all of them at once is how a gate gets switched off. Two
    things changed: W5 authored 82 ledger rows, and `_ret_of` was reading a
    field `flatten` never writes, so the note had in fact fired ZERO times in
    any language. Measured after the fix: 33 rows carry it across the three
    lanes and 20 had no ledger entry on the NATIVE surface the gate reads --
    small enough to enforce, so all twenty were authored rather than deferred.
    """
    detail_key = "native_detail" if key_bucket == "native_bucket" else "detail"
    buckets = {}
    for r in rows:
        b = r.get(key_bucket)
        if b:
            buckets[r["key"]] = b
    out = []
    for r in rows:
        b = r.get(key_bucket)
        if not b:
            continue
        ret_differs = bool((r.get(detail_key) or {}).get("ret_differs"))
        if b == "systematic" or (b == "same" and not ret_differs):
            continue
        if lookup(ledger, lang, r["key"], b, buckets)[0] is None:
            out.append((lang, "same:ret" if b == "same" else b, r["key"]))
    return out


def report(langs, show, check, suggest, include_internal, grep=None, topic=None,
           check_ported=False, require_disposition=False, editions=None):
    """One report per upstream edition, our side extracted once."""
    global EDITION
    editions = editions or [DEFAULT_EDITION]
    rc = 0
    for edition in editions:
        EDITION = edition
        if len(editions) > 1:
            print("\n##### upstream edition: %s #####" % edition)
        rc = max(rc, _report_one(langs, show, check, suggest, include_internal, grep,
                                 topic, check_ported, require_disposition))
    EDITION = DEFAULT_EDITION
    return rc


def _report_one(langs, show, check, suggest, include_internal, grep=None, topic=None,
                check_ported=False, require_disposition=False):
    ledger = ledger_for_edition(load_ledger())
    unledgered = []
    ported_unledgered = []
    misfiled = []
    same_shaped = []
    misdeclared = []
    false_absences = []
    per_lang_rows = []
    known_by_lang = {}
    ours_by_lang = {}
    contradictions = []
    with gate_scratch("api-parity") as tmpdir:
        for lang in langs:
            rows, prov, removed = run_lang(lang, tmpdir, include_internal)
            # issue 1323 -- every key the extraction knows, for the reverse walk:
            # both sides, every bucket, and the theirs records the public-surface
            # filter dropped (a row about one of those still names something).
            clang_ = {"c": "c", "cpp": "c++", "rust": "rust"}[lang]
            known_by_lang[lang] = {r["key"] for r in rows} | set(
                correlate.flatten(load_theirs(lang)["records"], clang_, "theirs"))
            ours_by_lang[lang] = {r["key"] for r in rows if r["bucket"] != "theirs-only"}
            ported_counts, native_counts = surface_counts(rows)
            counts = ported_counts
            by_key = {r["key"]: r["bucket"] for r in rows}

            # The gate runs on the NATIVE surface, which is the one the ledger
            # was written against. The ported surface is REPORTED and, for now,
            # not enforced -- see `--check-ported`.
            unledgered.extend(gate_rows(ledger, lang, rows, "native_bucket"))
            ported_only = [
                x for x in gate_rows(ledger, lang, rows, "bucket")
                if x not in set(unledgered)
            ]
            ported_unledgered.extend(ported_only)
            # RFC-0089's other half: a ledgered `divergence` whose shape
            # corresponds is the one difference no compiler mentions.
            same_shaped.extend(same_shaped_divergences(ledger, lang, rows))
            # phase-428 Q1: a refusal is a declaration, so a refuse-loud
            # subject must be on OUR side of the correlation.
            misdeclared.extend(misdeclared_refusals(ledger, lang, rows))
            false_absences.extend(misdeclared_absences(ledger, lang, rows))
            contradictions.extend(contradictory_verdicts(ledger, lang, rows))
            # phase-444 / issue 1463: a `gap` on a subject we declare is closed
            # unless it names the witness that proves it open.
            per_lang_rows.append((lang, rows))

            print("\n=== %s vs %s ===" % (lang, prov.get("package", "?")))
            if prov:
                bits = [f"{k}={v}" for k, v in sorted(prov.items()) if v]
                print("    " + "  ".join(bits))
            two_surfaces = native_counts and native_counts != ported_counts
            if two_surfaces:
                # issue 1020: the two questions, answered separately and in the
                # order a reader of the campaign's headline number needs them.
                print("    ported-file surface (what a file including "
                      "<rclcpp/rclcpp.hpp> reaches):")
                print("      " + _bucket_line(ported_counts))
                print("    native API surface (our own headers alone, the "
                      "denominator this lane used to report):")
                print("      " + _bucket_line(native_counts))
                moved = sum(1 for r in rows
                            if r.get("native_bucket") and
                            r["native_bucket"] != r["bucket"])
                added = sum(1 for r in rows if r.get("native_bucket") is None)
                print("      the compat shim reclassifies %d row(s) and adds "
                      "%d that do not exist natively" % (moved, added))
            else:
                print("    " + _bucket_line(counts))
            if removed:
                # Never silent: a filter that shrinks a number without saying
                # what it took reads exactly like progress.
                print(
                    "    not public API, excluded: "
                    + "  ".join("%s %d" % (t, n) for t, n in sorted(removed.items()))
                )
            elif include_internal:
                print("    --include-internal: comparing the whole ROS 2 surface")

            for r in rows:
                bucket = r["bucket"]
                if grep is not None and not grep.search(r["key"]):
                    continue
                if topic is not None and row_topic(r) != topic:
                    continue
                if bucket == "same" and "same" not in show:
                    continue
                if bucket != "same" and bucket not in show and show != {"all"}:
                    if show and "all" not in show:
                        continue
                entry, inherited = lookup(ledger, lang, r["key"], bucket, by_key)
                # A shard is the DEFAULT edition's topic inventory: a row filed
                # against Humble's headers is not misfiled because a later
                # edition moved the declaration (Jazzy split `qos_event.hpp`
                # into `event_handler.hpp`). An edition-scoped row is judged in
                # the editions it names, whose headers it was filed against.
                judge_shard = EDITION == DEFAULT_EDITION or bool(
                    (entry or {}).get("editions"))
                if entry is not None and not inherited and judge_shard:
                    want = row_topic(r)
                    was = misfiled_shard(entry, want)
                    if was:
                        misfiled.append((ledger_key(lang, r["key"]), was, want))
                verdict = (entry["verdict"] + "*") if (entry and inherited) else (
                    entry["verdict"] if entry else ""
                )
                if bucket == "systematic":
                    # The rule IS the explanation. Requiring a ledger row too
                    # would restate one sentence once per site, which is how the
                    # sentence stops being read.
                    verdict = "rule:" + ",".join(r["detail"]["rules"])
                mark = {"same": " ", "arity-only": "?", "systematic": "=",
                        "differs": "!", "ours-only": "+", "theirs-only": "-"}[bucket]
                # The two-surface annotation, per row. `[shim]` says a ported
                # file is the only way to reach our side of this row;
                # `native:X` says the native answer differs from the ported one
                # and states it, so a `same` the shim produced can never be
                # read as the native API having closed the gap.
                note = ""
                if r.get("surface") == PORTED:
                    note += "  [shim]"
                nb = r.get("native_bucket")
                if nb and nb != bucket:
                    note += "  native:%s" % nb
                disp = (entry or {}).get("disposition")
                if disp:
                    note += "  <%s>" % disp
                line = "  %s %-52s %-12s %s%s" % (
                    mark, r["key"], verdict or "UNLEDGERED", bucket, note)
                print(line)
                # phase-428 W6 remainder: a `same` row that is gated ONLY on its
                # return type has to say so, or it reads as a spurious failure
                # of a row the report just called `same`.
                rd = r.get("detail") or {}
                if rd.get("ret_differs"):
                    print("      returns  theirs %s  ->  ours %s"
                          % (rd["theirs_ret"], rd["ours_ret"]))
                if bucket in ("differs", "systematic", "arity-only") and r.get("detail"):
                    print(
                        "      ours   %s\n      theirs %s"
                        % (
                            correlate.render_params(r["ours"]),
                            correlate.render_params(r["theirs"]),
                        )
                    )

            if suggest:
                pairs = correlate.suggest_renames(rows)
                print(
                    "\n  possible renames (%d) -- SIMILARITY, not evidence; confirm each\n"
                    "  before writing a ledger row, and expect false pairs:" % len(pairs)
                )
                for ours_key, theirs_key, ratio in pairs:
                    print("    %.2f  %-42s ->  %s" % (ratio, ours_key, theirs_key))

    def _list(rows_):
        for lang_, bucket_, key_ in rows_[:40]:
            print("  %s:%s  (%s)  %s" % (lang_, key_, bucket_, ledger_files.row_filename(
                ledger_key(lang_, key_))), file=sys.stderr)
        if len(rows_) > 40:
            print("  ... and %d more" % (len(rows_) - 40), file=sys.stderr)

    if ported_unledgered:
        # Printed ALWAYS, gated only under `--check-ported`. These are the rows
        # the compat shim opened up and nobody has classified, and the whole
        # point of stage 0 is that the number stops being invisible. Most are
        # the same mechanism: the shim ships `NodeOptions`, `Logger` and
        # `Server` as names, so those types stop being `theirs-only`, so their
        # members stop inheriting "we do not have this type" -- and a gap INSIDE
        # a type we ship is a different claim that has to be argued on its own.
        print(
            "\n%d item(s) on the PORTED-FILE surface have no ledger entry "
            "(reported, not gated -- phase-417 W-M2 classifies them; "
            "--check-ported gates them now):" % len(ported_unledgered),
            file=sys.stderr,
        )
        _list(ported_unledgered)

    if check:
        if misfiled:
            print(
                "\n%d ledger row(s) sit in the wrong topic directory "
                "(all listed; the move is a file rename):" % len(misfiled),
                file=sys.stderr,
            )
            for key, was, want in misfiled:
                fn = ledger_files.row_filename(key)
                print("  %s  is in %s/%s, belongs in %s/%s" % (key, was, fn, want, fn),
                      file=sys.stderr)
            return 1
        if contradictions:
            print(
                "\n%d ledger row(s) carry a verdict their bucket rules out (issue 1042). "
                "A row about THEIR side expires when the recorded surface moves:"
                % len(contradictions),
                file=sys.stderr,
            )
            for key, reason in contradictions:
                print("  %s  %s" % (key, reason), file=sys.stderr)
            return 1
        orphans = orphan_rows(ledger, known_by_lang)
        if orphans:
            print(
                "\n%d ledger row(s) are not backed by the extraction (issue 1323). A row "
                "is a written claim about what a porting user gets; one that outlives "
                "its subject keeps making it:" % len(orphans),
                file=sys.stderr,
            )
            for key, reason in orphans:
                print("  %s  %s" % (key, reason), file=sys.stderr)
            return 1
        dead_targets = dead_rename_targets(ledger, ours_by_lang)
        if dead_targets:
            print(
                "\n%d landed rename row(s) point at a name we no longer ship. The row "
                "is where a porting user looks up what an old name became:"
                % len(dead_targets),
                file=sys.stderr,
            )
            for key, reason in dead_targets:
                print("  %s  %s" % (key, reason), file=sys.stderr)
            return 1
        if set(langs) == set(LANGS):
            # Every edition's surface, not this run's: one ledger serves both,
            # and a row quoting Jazzy's `Rate(double, Clock::SharedPtr)` is
            # right while the Humble pass is running.
            records = [r for lang in langs for r in _OURS_CACHE[lang]]
            for lang in langs:
                for edition in EDITIONS:
                    path = theirs_path(lang, edition)
                    if os.path.exists(path):
                        with open(path) as fh:
                            records.extend(json.load(fh)["records"])
            index = signature_arities(records)
            misquoted = misquoted_signatures(ledger, index)
            if misquoted:
                print(
                    "\n%d ledger row(s) quote a call whose argument count no declaration "
                    "of that name accepts (phase-515 W0). A quoted signature is a claim "
                    "about the code; re-read the code and correct the prose:"
                    % len(misquoted),
                    file=sys.stderr,
                )
                for key, reason in misquoted:
                    print("  %s  %s" % (key, reason), file=sys.stderr)
                return 1
            unresolved = unresolved_names(ledger, known_identifiers(records))
            if unresolved:
                print(
                    "\n%d ledger row(s) name a symbol that exists nowhere "
                    "(phase-515 W0.b/W0.c). A name in a `why` is a claim that it ships; "
                    "correct the prose, state the history in `retired_names`, or list "
                    "another project's name in `foreign_names`:"
                    % len(unresolved),
                    file=sys.stderr,
                )
                for key, reason in unresolved:
                    print("  %s  %s" % (key, reason), file=sys.stderr)
                return 1
        closed = closed_gap_findings(ledger, per_lang_rows)
        if closed:
            print(
                "\n%d `gap` ledger row(s) may be CLOSED (issue 1463). A gap says ROS 2 "
                "has it and we do not. Once our side declares the subject, or the "
                "row's witness has left the tree, nothing else can tell. Delete the "
                "row -- or, if a BEHAVIOUR is still owed under a name we ship, give it "
                "`\"owed\": {\"what\": ..., \"witness\": {\"file\": ..., \"text\": ...}}` "
                "naming the literal that exists BECAUSE it is owed (SCHEMA.md "
                "\"owed\"). A disposition does not exempt a gap:" % len(closed),
                file=sys.stderr,
            )
            for key, reason in closed:
                print("  %s  -- %s" % (key, reason), file=sys.stderr)
            return 1
        if require_disposition:
            missing = undisposed(ledger)
            if missing:
                print(
                    "\n%d `declined` ledger row(s) carry no disposition. RFC-0089: "
                    "a decline that does not say what a porting user GETS is not "
                    "actionable. Add `\"disposition\"` -- one of: %s"
                    % (len(missing), ", ".join(DISPOSITIONS)),
                    file=sys.stderr,
                )
                for key in missing[:40]:
                    print("  " + key, file=sys.stderr)
                if len(missing) > 40:
                    print("  ... and %d more" % (len(missing) - 40), file=sys.stderr)
                return 1
            shaped = sorted(set(same_shaped))
            if shaped:
                print(
                    "\n%d `divergence` ledger row(s) whose SHAPE corresponds carry no "
                    "disposition. The name exists, the arity and return type agree, so "
                    "a ported file COMPILES and nothing tells the user the contract "
                    "changed -- which is the case RFC-0089 exists for. Add "
                    "`\"disposition\"` -- one of: %s"
                    % (len(shaped), ", ".join(DISPOSITIONS)),
                    file=sys.stderr,
                )
                for key in shaped[:40]:
                    print("  " + key, file=sys.stderr)
                if len(shaped) > 40:
                    print("  ... and %d more" % (len(shaped) - 40), file=sys.stderr)
                return 1
            bad_refusals = sorted(set(misdeclared))
            if bad_refusals:
                print(
                    "\n%d `refuse-loud` ledger row(s) name a symbol our side does not "
                    "DECLARE (the key correlates theirs-only). A refusal is a declaration "
                    "-- a `static_assert` or deleted overload whose message names the "
                    "constraint and the alternative (RFC-0089 Part I) -- so what a porting "
                    "user actually gets here is `undeclared identifier`, which is `absent`. "
                    "Relabel the row `absent`, or write the refusal."
                    % len(bad_refusals),
                    file=sys.stderr,
                )
                for key in bad_refusals[:40]:
                    print("  " + key, file=sys.stderr)
                if len(bad_refusals) > 40:
                    print("  ... and %d more" % (len(bad_refusals) - 40), file=sys.stderr)
                return 1
            absences = sorted(set(false_absences))
            if absences:
                print(
                    "\n%d `absent` ledger row(s) name a symbol our side DOES declare (the "
                    "key correlates in a declaring bucket). `absent` tells a porting user "
                    "the name does not exist; it does, so the row's reason describes an "
                    "API that has since changed (phase-515 P3). Re-verdict the row from "
                    "the code, or delete it if the name now matches upstream:"
                    % len(absences),
                    file=sys.stderr,
                )
                for key in absences[:40]:
                    print("  " + key, file=sys.stderr)
                if len(absences) > 40:
                    print("  ... and %d more" % (len(absences) - 40), file=sys.stderr)
                return 1
            uncited = unreferenced_refusals(ledger, refusal_macros())
            if uncited:
                print(
                    "\n%d C++ refusal message(s) are defined in nros-cpp's headers and "
                    "cited by NO ledger row. A refusal that refuses correlates `same`, so "
                    "`--check` never asks for its row; this is the only place the ledger "
                    "learns it exists. Cite the macro by name in the `why` of the row for "
                    "the name it refuses (and make that row `refuse-loud` if the whole "
                    "name refuses):" % len(uncited),
                    file=sys.stderr,
                )
                for macro in uncited:
                    print("  " + macro, file=sys.stderr)
                return 1
        failing = list(unledgered) + (ported_unledgered if check_ported else [])
        if failing:
            print(
                "\n%d item(s) differ with no ledger entry. Add each row as its own file,\n"
                "%s/<topic>/<file shown>, carrying its \"key\" (`--topic <name>`\n"
                "shows the stage), with one of: %s"
                % (len(failing), os.path.relpath(LEDGER_DIR, ROOT), ", ".join(VERDICTS)),
                file=sys.stderr,
            )
            _list(failing)
            return 1
        print("\nevery divergence carries a ledger entry")
    return 0


def self_test():
    """Exercise the correlator on hand-built records, not on the real surfaces.

    The real surfaces need clang, a ROS install and a nightly toolchain; a
    self-test that needs those is a self-test that gets skipped.
    """
    failures = []

    def check(name, got, want):
        if got != want:
            failures.append("%s: got %r want %r" % (name, got, want))

    # issue 1626 -- the registry-failure classifier. The four measured shapes
    # must classify as network; a real cargo error must NOT, or a broken crate
    # would read as "re-run the job".
    for _name, _err in [
        ("http2 framing", "error: failed to get `ignore` as a dependency of package `tokei v14.0.0`\n"
                          "Caused by:\n  unable to update registry `crates-io`\n"
                          "Caused by:\n  download of ig/no/ignore failed\n"
                          "Caused by:\n  curl failed\nCaused by:\n  [16] Error in the HTTP2 framing layer\n"),
        ("connect timeout", "error: failed to get `pastey` as a dependency of package `nros v0.6.0`\n"
                            "  download of pa/st/pastey failed\n"
                            "  [28] Timeout was reached (Connection timed out after 30002 milliseconds)\n"),
        ("refused", "error: failed to download from `https://static.crates.io/crates/minijinja/2.21.0/download`\n"
                    "Caused by:\n  [7] Could not connect to server\n"),
        ("dns", "Caused by:\n  [6] Could not resolve host: index.crates.io\n"),
    ]:
        check("registry failure: %s classifies as network" % _name,
              extract_rust.is_registry_failure(_err), True)
    for _name, _err in [
        ("compile error", "error[E0425]: cannot find value `x` in this scope\n"),
        ("resolver", "error: failed to select a version for `serde`.\n"),
        ("missing feature", "error: Package `nros v0.6.0` does not have the feature `nope`\n"),
        ("empty", ""),
    ]:
        check("registry failure: %s is NOT network" % _name,
              extract_rust.is_registry_failure(_err), False)

    # issue 1323 -- the reverse walk, both directions, plus its two exemptions.
    _known = {"cpp": {"Node", "Node::spin", "QoS"}}
    _row = {"verdict": "extension", "why": "x"}
    check("orphan: a live row passes",
          orphan_rows({"cpp:Node::spin": dict(_row)}, _known), [])
    check("orphan: a dead row fails",
          [k for k, _ in orphan_rows({"cpp:create_executor": dict(_row)}, _known)],
          ["cpp:create_executor"])
    check("orphan: a glob is live while it matches",
          orphan_rows({"cpp:Node::*": dict(_row)}, _known), [])
    check("orphan: a glob matching nothing fails",
          [k for k, _ in orphan_rows({"cpp:Gone::*": dict(_row)}, _known)], ["cpp:Gone::*"])
    check("orphan: `retired` keeps a dead row",
          orphan_rows({"cpp:try_recv": dict(_row, retired="deleted by W6")}, _known), [])
    check("orphan: `unextracted` keeps a dead row",
          orphan_rows({"cpp:RCLCPP_INFO_THROTTLE": dict(_row, unextracted="a macro")}, _known), [])
    check("orphan: a marker on a LIVE row fails",
          [k for k, _ in orphan_rows({"cpp:QoS": dict(_row, retired="stale")}, _known)], ["cpp:QoS"])
    check("orphan: a language not run is not judged",
          orphan_rows({"rust:Anything": dict(_row)}, _known), [])
    check("orphan: an empty marker is refused",
          [p for p in validate_ledger({"cpp:x": dict(_row, retired="  ")}) if "issue 1323" in p] != [],
          True)

    # A landed rename must point at a name we still ship.
    _ours = {"c": {"polling_service_send_response_raw"},
             "cpp": {"PollService::send_response", "Client::service_is_ready"}}
    _rn = lambda to: dict(_row, verdict="rename", rename={"to": to, "status": "landed"})
    check("rename: a live C target passes (prefix folded)",
          dead_rename_targets({"c:x": _rn("rclc_polling_service_send_response_raw")}, _ours), [])
    check("rename: a dead C target fails",
          [k for k, _ in dead_rename_targets(
              {"c:x": _rn("nros_service_send_response_raw")}, _ours)], ["c:x"])
    check("rename: a relative method resolves on the row's type",
          dead_rename_targets({"cpp:Client::server_available": _rn("service_is_ready")}, _ours), [])
    check("rename: a signature's CALLED name is the target",
          rename_target_key("c:x", "rcl_ret_t rclc_foo_count(server, size_t *out)"), "foo_count")
    check("rename: a target only upstream has fails",
          [k for k, _ in dead_rename_targets(
              {"cpp:Service::send_reply": _rn("Service::send_response")}, _ours)],
          ["cpp:Service::send_reply"])
    check("rename: a non-landed rename is not judged",
          dead_rename_targets({"c:x": dict(_row, verdict="rename",
                                           rename={"to": "gone", "status": "blocked-needs-decision"})},
                              _ours), [])
    check("rename: a language not run is not judged",
          dead_rename_targets({"rust:X": _rn("gone")}, _ours), [])

    # issue 1042 -- a verdict its bucket rules out.
    def _cv(verdict, bucket, **extra):
        led = {"rust:X": dict({"verdict": verdict, "why": "x"}, **extra)}
        return [k for k, _ in contradictory_verdicts(
            led, "rust", [{"key": "X", "bucket": bucket, "native_bucket": bucket}])]
    check("contradiction: extension on same", _cv("extension", "same"), ["rust:X"])
    check("contradiction: extension on theirs-only", _cv("extension", "theirs-only"), ["rust:X"])
    check("contradiction: extension on ours-only is fine", _cv("extension", "ours-only"), [])
    check("contradiction: declined on ours-only", _cv("declined", "ours-only"), ["rust:X"])
    check("contradiction: refuse-loud declined on ours-only is fine",
          _cv("declined", "ours-only", disposition="refuse-loud"), [])
    check("contradiction: divergence on same is fine", _cv("divergence", "same"), [])
    check("refresh names a row citing a newly recorded name",
          rows_citing_new_names({"rust:ActionClient": {"why": "rclrs has no `ActionClient`"},
                                 "rust:Other": {"why": "about `Timer`"}},
                                "rust", {"rclrs::Timer"}, {"rclrs::Timer", "rclrs::ActionClient"}),
          [("rust:ActionClient", {"ActionClient"})])
    # ...and an enum against a struct is never "same-shaped" (issue 1042).
    check("kinds: enum vs struct never correspond",
          kinds_never_correspond({"ours": {"kind": "enum"}, "theirs": {"kind": "type"}}), True)
    check("kinds: struct vs alias may correspond",
          kinds_never_correspond({"ours": {"kind": "type"}, "theirs": {"kind": "alias"}}), False)

    check("c prefix ours", correlate.normalize("c", "ours", "nros_publisher_init", "function"), "publisher_init")
    check("c prefix theirs", correlate.normalize("c", "theirs", "rclc_publisher_init", "function"), "publisher_init")
    check(
        "cpp method",
        correlate.normalize("c++", "ours", "nros::Node::create_publisher", "function"),
        "Node::create_publisher",
    )
    check(
        "rust State fold",
        correlate.normalize("rust", "theirs", "rclrs::NodeState::create_publisher", "function"),
        "Node::create_publisher",
    )
    check(
        "rust State type folds",
        correlate.normalize("rust", "theirs", "rclrs::PublisherState", "type"),
        "Publisher",
    )
    state_rows = correlate.compare(
        correlate.flatten(
            [{"kind": "type", "qual": "nros::Publisher", "name": "Publisher",
              "members": [{"name": "publish", "params": [{"type": "&M"}], "ret": "", "template": []}]}],
            "rust", "ours"),
        correlate.flatten(
            [{"kind": "type", "qual": "rclrs::PublisherState", "name": "PublisherState",
              "members": [{"name": "publish", "params": [{"type": "&M"}], "ret": "", "template": []}]}],
            "rust", "theirs"),
        "rust",
    )
    check(
        "an rclrs State split is not a divergence",
        {r["key"]: r["bucket"] for r in state_rows}.get("Publisher::publish"),
        "same",
    )
    check(
        "rust NodeCtx synonym",
        correlate.normalize("rust", "ours", "nros::node::NodeCtx::create_publisher", "function"),
        "Node::create_publisher",
    )
    check("cpp type", correlate.normalize("c++", "ours", "nros::QoS", "type"), "QoS")
    check(
        "rclcpp Base fold",
        correlate.normalize("c++", "theirs", "rclcpp::PublisherBase::get_topic_name", "function"),
        "Publisher::get_topic_name",
    )
    check(
        "a real *Base type is not folded",
        correlate.normalize("c++", "theirs", "rclcpp::node_interfaces::NodeBase::get_name", "function"),
        "NodeBase::get_name",
    )
    # The type key must fold as well -- member keys are built from it, so
    # folding only the method owner changes nothing at all.
    check(
        "rclcpp Base type folds",
        correlate.normalize("c++", "theirs", "rclcpp::PublisherBase", "type"),
        "Publisher",
    )
    base_rows = correlate.compare(
        correlate.flatten(
            [{"kind": "type", "qual": "nros::Publisher", "name": "Publisher",
              "members": [{"name": "get_topic_name", "params": [], "ret": "", "template": []}]}],
            "c++", "ours"),
        correlate.flatten(
            [{"kind": "type", "qual": "rclcpp::PublisherBase", "name": "PublisherBase",
              "members": [{"name": "get_topic_name", "params": [], "ret": "", "template": []}]}],
            "c++", "theirs"),
        "c++",
    )
    check(
        "an inheritance split is not a divergence",
        {r["key"]: r["bucket"] for r in base_rows}.get("Publisher::get_topic_name"),
        "same",
    )
    check("type noise", correlate.canon_type("const std::string &"), "string&")
    # phase-427 W7 -- a LEADING `::` is the same type. The namespace strips are
    # `^`-anchored, so before this the two spellings canonicalised differently
    # and SEVEN C++ rows read `systematic` for nothing but a `::`: our hosted
    # overloads are written `::std::string` and upstream's are `std::string`, so
    # `Node::declare_parameter` and five siblings reported `rule:cstr-not-string`
    # over an overload we actually ship. Both directions pinned, because a fix
    # that stripped `::` from EVERY position would also erase the difference
    # between `A::B` and `B`.
    check("leading :: is the same type",
          correlate.canon_type("const ::std::string &"), "string&")
    check("leading :: on our namespace",
          correlate.canon_type("const ::nros::QoS &"), "QoS&")
    check("an inner :: is not noise",
          correlate.canon_type("Node::SharedPtr"), "Node::SharedPtr")

    ours = correlate.flatten(
        [
            {
                "kind": "type",
                "qual": "nros::Node",
                "name": "Node",
                "members": [
                    {"name": "create_publisher", "params": [{"type": "const char *"}], "ret": "", "template": []},
                    {"name": "only_ours", "params": [], "ret": "", "template": []},
                ],
            }
        ],
        "c++",
        "ours",
    )
    theirs = correlate.flatten(
        [
            {
                "kind": "type",
                "qual": "rclcpp::Node",
                "name": "Node",
                "members": [
                    {
                        "name": "create_publisher",
                        "params": [{"type": "const std::string &"}, {"type": "const rclcpp::QoS &"}],
                        "ret": "",
                        "template": [],
                    },
                    {"name": "only_theirs", "params": [], "ret": "", "template": []},
                ],
            }
        ],
        "c++",
        "theirs",
    )
    rows = {r["key"]: r["bucket"] for r in correlate.compare(ours, theirs, "c++")}
    check("Node same", rows.get("Node"), "same")

    # A library prefix is not a type difference; a meaning is.
    handles = correlate.shares_only_arity(
        {"overloads": [{"params": [{"type": "struct rcl_client_t *"}]}]},
        {"overloads": [{"params": [{"type": "rcl_client_t *"}]}]},
    )
    check("prefixed handles are the same type", handles, False)
    # A defaulted tail must be trimmed before positions are compared, or
    # `spin(int32_t = 10)` against `spin()` reads as arity-only.
    check(
        "a defaulted tail does not make a call arity-only",
        correlate.shares_only_arity(
            {"overloads": [{"params": [{"type": "int32_t", "default": True}]}]},
            {"overloads": [{"params": []}]},
        ),
        False,
    )
    check(
        "a shared arity with no shared position is not `same`",
        correlate.shares_only_arity(
            {"overloads": [{"params": [{"type": "const char *"}, {"type": "uint8_t"}]}]},
            {"overloads": [{"params": [{"type": "int"}, {"type": "char **"}]}]},
        ),
        True,
    )

    # A defaulted parameter must not read as a divergence -- `spin(int32_t = 10)`
    # against `spin()` is the convergence issue 0338 landed on purpose.
    defaulted = correlate.flatten(
        [
            {
                "kind": "type",
                "qual": "nros::Executor",
                "name": "Executor",
                "members": [
                    {
                        "name": "spin",
                        "params": [{"type": "int32_t", "default": True}],
                        "ret": "",
                        "template": [],
                    }
                ],
            }
        ],
        "c++",
        "ours",
    )
    plain = correlate.flatten(
        [
            {
                "kind": "type",
                "qual": "rclcpp::Executor",
                "name": "Executor",
                "members": [{"name": "spin", "params": [], "ret": "", "template": []}],
            }
        ],
        "c++",
        "theirs",
    )
    drows = {r["key"]: r["bucket"] for r in correlate.compare(defaulted, plain, "c++")}
    check("default arg is not a divergence", drows.get("Executor::spin"), "same")

    rename_rows = correlate.compare(
        correlate.flatten(
            [{"kind": "function", "qual": "nros::make_publisher", "name": "make_publisher",
              "params": [], "ret": "", "template": []}],
            "c++", "ours"),
        correlate.flatten(
            [{"kind": "function", "qual": "rclcpp::create_publisher", "name": "create_publisher",
              "params": [], "ret": "", "template": []}],
            "c++", "theirs"),
        "c++",
    )
    pairs = correlate.suggest_renames(rename_rows)
    check("rename suggested", [(a, b) for a, b, _ in pairs], [("make_publisher", "create_publisher")])
    check(
        "unlike names are not paired",
        correlate.suggest_renames(
            correlate.compare(
                correlate.flatten(
                    [{"kind": "function", "qual": "nros::zzz_board_locator", "name": "zzz_board_locator",
                      "params": [], "ret": "", "template": []}],
                    "c++", "ours"),
                correlate.flatten(
                    [{"kind": "function", "qual": "rclcpp::spin", "name": "spin",
                      "params": [], "ret": "", "template": []}],
                    "c++", "theirs"),
                "c++",
            )
        ),
        [],
    )
    check("arity differs", rows.get("Node::create_publisher"), "differs")
    check("ours-only", rows.get("Node::only_ours"), "ours-only")
    check("theirs-only", rows.get("Node::only_theirs"), "theirs-only")

    # A ledger row must not be able to claim a verdict this tool does not know:
    # a typo'd verdict that silently satisfies the gate is the failure mode a
    # ledger is supposed to prevent.
    merged = load_ledger()
    failures.extend(validate_ledger(merged))

    # And the duplicate-key hook must hand back real dicts, nested objects
    # included -- returning the pair list detects the duplicates and leaves
    # every `rename` / `their_rename` as a list of tuples for everything
    # downstream, which is how a validator ended up rejecting well-formed rows.
    unparsed = sorted(
        k for k, v in merged.items()
        if any(isinstance(x, list) and x and isinstance(x[0], tuple) for x in v.values())
    )
    if unparsed:
        failures.append("load_ledger left nested objects unparsed: %r" % (unparsed[:3],))

    # ...and every upstream-shaped `provides` target must RESOLVE. Two rows
    # named `rclrs::log_trace`, which does not exist -- rclrs stops at `debug`.
    # Generated mechanically from the macro name, which is exactly what the
    # `provides` authoring pass avoided by hand-writing each arrow.
    surfaces = {}
    for lang in ("c", "cpp", "rust"):
        try:
            surfaces[lang] = load_theirs(lang)
        except Exception:  # a surface file may be absent on a partial checkout
            pass
    provides_complaints = _validate_provides_targets(load_ledger(), surfaces)
    failures.extend(provides_complaints)

    # The validator must also CATCH one, or it proves only that today's ledger
    # is today's ledger.
    planted = _validate_provides_targets(
        {"rust:x": {"verdict": "divergence", "why": "x",
                    "provides": ["rclrs::log_trace"]}},
        surfaces,
    )
    if surfaces and not planted:
        failures.append("a `provides` naming a symbol no surface declares was accepted")

    # And the validator itself must reject each shape, or it only proves the
    # ledger on disk is the ledger on disk.
    bad = {
        "cpp:A": {"verdict": "typo", "why": "x", "_shard": "cpp"},
        "cpp:B": {"verdict": "gap", "why": "  ", "_shard": "cpp"},
        "cpp:E": {"verdict": "gap", "why": "x", "_shard": "nonsense",
                  "_file": "nonsense/cpp.E.json"},
        "go:D": {"verdict": "gap", "why": "x", "_shard": "go"},
    }
    caught = validate_ledger(bad)
    for needle in ("unknown verdict", "empty reason", "is not a topic",
                   "unknown language"):
        if not any(needle in c for c in caught):
            failures.append("validate_ledger missed %r" % needle)

    # issue 1091 -- one file per row. The shard identity `--check` uses to
    # refuse a row in the wrong stage is now the DIRECTORY the row file sits
    # in, so it is proved end to end: a `qos` row planted under `node/` goes
    # through the real writer and loader and must come back misfiled, while the
    # same row under `qos/` must not. And every way the layout can lose a row
    # silently -- a file the loader skips, a name two keys share, one key in two
    # files -- has to be a refusal, or the per-row split only moved the
    # duplicate-key hazard from one file into many.
    tricky = ["cpp:rclcpp::Node::now", "cpp:a.b", "cpp:a:b", "c:action_*",
              "cpp:GenericTimer::GenericTimer<FunctorT, >", "cpp:a~2A", "cpp:a*",
              "rust:Node::create_timer_on_clock"]
    names_ = [ledger_files.row_filename(k) for k in tricky]
    check("row_filename is injective", len(set(names_)), len(tricky))
    check("row_filename is filesystem-safe",
          [n for n in names_ if not re.fullmatch(r"[A-Za-z0-9_.~-]+\.json", n)], [])
    qos_row = {"key": "QoS::keep_last", "theirs": {"header": "rclcpp/qos.hpp"}}
    check("the planted row's own topic", row_topic(qos_row), "qos")
    with tempfile.TemporaryDirectory() as plant:
        ledger_files.write_row(plant, "node", "cpp:QoS::keep_last",
                               {"verdict": "gap", "why": "x"})
        ledger_files.write_row(plant, "qos", "cpp:QoS::history",
                               {"verdict": "gap", "why": "x"})
        planted = load_ledger(plant)
        check("a row under the wrong topic directory is misfiled",
              misfiled_shard(planted.get("cpp:QoS::keep_last"), row_topic(qos_row)), "node")
        check("a row under its own topic directory is not",
              misfiled_shard(planted.get("cpp:QoS::history"), row_topic(qos_row)), None)
        check("a row file names its file", planted["cpp:QoS::keep_last"]["_file"],
              "node/" + ledger_files.row_filename("cpp:QoS::keep_last"))

    def refused(build):
        with tempfile.TemporaryDirectory() as plant:
            build(plant)
            try:
                load_ledger(plant)
            except ledger_files.LedgerError as exc:
                return str(exc)
        return None

    def write(plant, rel, text):
        os.makedirs(os.path.dirname(os.path.join(plant, rel)), exist_ok=True)
        with open(os.path.join(plant, rel), "w") as fh:
            fh.write(text)

    for what, build, needle in [
        ("a retired top-level shard", lambda d: write(
            d, "node.json", '{"cpp:X": {"verdict": "gap", "why": "x"}}'), "retired"),
        ("a row file with no key", lambda d: write(
            d, "node/cpp.X.json", '{"verdict": "gap", "why": "x"}'), "no \"key\""),
        ("a row file named for another key", lambda d: write(
            d, "node/cpp.Y.json", '{"key": "cpp:X", "verdict": "gap", "why": "x"}'),
         "rename the file"),
        ("one key in two topics", lambda d: (
            ledger_files.write_row(d, "node", "cpp:X", {"verdict": "gap", "why": "x"}),
            ledger_files.write_row(d, "qos", "cpp:X", {"verdict": "gap", "why": "y"})),
         "is in both"),
        ("a field twice in one row file", lambda d: write(
            d, "node/cpp.X.json", '{"key": "cpp:X", "why": "a", "why": "b"}'),
         "more than once"),
        ("a loader field in a row file", lambda d: write(
            d, "node/cpp.X.json", '{"key": "cpp:X", "why": "a", "_shard": "qos"}'),
         "`_`-prefixed"),
    ]:
        got = refused(build)
        if got is None or needle not in got:
            failures.append("ledger layout: %s was not refused (got %r)" % (what, got))
    check("a well-formed planted ledger is not refused", refused(lambda d: (
        ledger_files.write_rows(d, "node", {"cpp:X": {"verdict": "gap", "why": "x"}},
                                doc=["planted"]))), None)

    # `their-rename` says the defect is UPSTREAM's, so it is the one verdict a
    # row could claim to excuse itself. Each way of claiming it without the
    # evidence has to be caught, and the well-formed row has to be accepted --
    # a validator that rejects everything is as useless as one that rejects
    # nothing.
    good_tr = {
        "verdict": "their-rename",
        "why": "x",
        "their_rename": {
            "ours": "rclc_clock_is_valid",
            "majority": ["rcl: 14 x `rcl_*_is_valid`"],
            "outlier": "rcl_clock_valid",
        },
    }
    if validate_their_rename("c:clock_valid", good_tr):
        failures.append("a well-formed their-rename row was rejected")
    tr_cases = [
        ("needs a `their_rename` object",
         {"verdict": "their-rename", "why": "x"}),
        ("belongs only",
         dict(good_tr, verdict="declined")),
        ("is missing 'outlier'",
         {"verdict": "their-rename", "why": "x",
          "their_rename": {"ours": "a", "majority": ["rclcpp: b"]}}),
        ("cites no upstream",
         {"verdict": "their-rename", "why": "x",
          "their_rename": {"ours": "a", "outlier": "b",
                           "majority": ["our own C and C++ agree"]}}),
        ("must be a list",
         {"verdict": "their-rename", "why": "x",
          "their_rename": {"ours": "a", "outlier": "b", "majority": "rclcpp"}}),
    ]
    for needle, row in tr_cases:
        if not any(needle in c for c in validate_their_rename("c:x", row)):
            failures.append("validate_their_rename missed %r" % needle)

    # A type-level row covers its members only when both sit in the same
    # bucket. The negative case is the one that matters: a gap INSIDE a type we
    # ship is a different claim from not shipping the type.
    led = {"cpp:Node": {"verdict": "gap", "why": "x"}}
    got, inh = lookup(led, "cpp", "Node::create_wall_timer", "theirs-only",
                      {"Node": "theirs-only"})
    if not (got and inh):
        failures.append("a member did not inherit its type's verdict")
    got, inh = lookup(led, "cpp", "Node::create_wall_timer", "theirs-only",
                      {"Node": "same"})
    if got is not None:
        failures.append("a member inherited a verdict across differing buckets")
    got, inh = lookup(led, "cpp", "Node", "theirs-only", {"Node": "theirs-only"})
    if got is None or inh:
        failures.append("a type's own row was reported as inherited")

    # A glob covers a family, but only inside the bucket it declares.
    globbed = {
        "c:action_*": {"verdict": "gap", "why": "x", "bucket": "theirs-only"},
        "c:action_server_init": {"verdict": "divergence", "why": "y"},
    }
    got, inh = lookup(globbed, "c", "action_publish_feedback", "theirs-only", {})
    if not (got and inh and got["verdict"] == "gap"):
        failures.append("a glob row did not cover its family")
    got, _ = lookup(globbed, "c", "action_publish_feedback", "differs", {})
    if got is not None:
        failures.append("a glob row covered a bucket it did not declare")
    got, inh = lookup(globbed, "c", "action_server_init", "theirs-only", {})
    if not got or inh or got["verdict"] != "divergence":
        failures.append("an exact row lost to a glob")
    if not any("must declare the bucket" in c for c in validate_ledger(
            {"c:foo_*": {"verdict": "gap", "why": "x"}})):
        failures.append("a bucketless glob row was accepted")

    # ---------------------------------------------------------------- W0.a
    # issue 1020: the C++ lane must SEE every header that carries our surface,
    # and must not merge two answers into one number. The shim it named is gone
    # and its namespace is ours now (phase-428), so what is pinned below is the
    # ROOTING and the two directions of the widening; the surface MACHINERY is
    # still pinned further down (`surface_counts`, the per-surface gate).

    # Every TU must parse a real header of ours. A TU pointed at nothing
    # extracts nothing and reports the fix as done -- the failure that made the
    # old filename assertion worth having, kept after the filename went away.
    for label, source, _extra, _roots, _marks in CPP_TRANSLATION_UNITS:
        check("TU %r reads one of our headers" % label,
              source.startswith('#include "rclcpp/') and source.rstrip().endswith('"'),
              True)

    # ------------------------------------------------- phase-428: two
    # vocabularies, ONE surface. The maintainer ruled `rclcpp::` the home of our
    # C++ API, so rooting our side at `nros` alone measured the half we are
    # deprecating and reported a class we DEFINE as a name only ROS 2 has.
    #
    # Pinned in BOTH directions, because the obvious fix -- widen until nothing
    # is theirs-only -- would make the tool blind in exactly the direction it
    # exists to see.
    check("every C++ TU is rooted at the vocabulary we ship",
          [t[3] for t in CPP_TRANSLATION_UNITS],
          [OUR_CPP_ROOTS] * len(CPP_TRANSLATION_UNITS))
    check("our home namespace counts as ours",
          extract_cxx.in_scope("rclcpp::", OUR_CPP_ROOTS), True)
    check("the namespace we are phasing out still counts as ours",
          extract_cxx.in_scope("nros::", OUR_CPP_ROOTS), True)
    # A NAMED list, not a prefix match: `rclcpp::detail` is upstream's own
    # internals, and admitting it would import a private surface as ours.
    check("the widening is a named list, not a wildcard",
          extract_cxx.in_scope("rclcpp::detail::", OUR_CPP_ROOTS), False)

    # Direction 1 -- a name WE declare in `rclcpp::` is ours, on the NATIVE
    # surface. Before the widening this record could only reach the correlator
    # from the compat TU, which stamped `surface: ported`, and its
    # `native_bucket` read `theirs-only`: the tool disowning our own class.
    home_ours = correlate.flatten(
        [{"kind": "type", "qual": "rclcpp::Node", "name": "Node",
          "members": [{"name": "create_publisher",
                       "params": [{"type": "const char *"}],
                       "ret": "", "template": []}]}],
        "c++", "ours")
    # Direction 2 -- upstream declares `Waitable` and our headers do not. The
    # widening must not touch it: `theirs` comes from the recorded upstream
    # surface, so widening OUR roots can only ever move a name we DECLARE.
    home_theirs = correlate.flatten(
        [{"kind": "type", "qual": "rclcpp::Node", "name": "Node",
          "members": [{"name": "create_publisher",
                       "params": [{"type": "const std::string &"}],
                       "ret": "", "template": []}]},
         {"kind": "type", "qual": "rclcpp::Waitable", "name": "Waitable",
          "members": [{"name": "is_ready", "params": [], "ret": "bool",
                       "template": []}]}],
        "c++", "theirs")
    home_rows = {r["key"]: r["bucket"]
                 for r in correlate.compare(home_ours, home_theirs, "c++")}
    check("a name we define in rclcpp:: is ours, not theirs-only",
          home_rows.get("Node"), "same")
    check("its members are ours too", home_rows.get("Node::create_publisher"),
          "systematic")
    check("a name only upstream defines stays theirs-only",
          home_rows.get("Waitable"), "theirs-only")
    check("and so do its members", home_rows.get("Waitable::is_ready"),
          "theirs-only")
    check("an unmarked rclcpp:: record lands on the NATIVE surface",
          home_ours["Node"].get("surface"), NATIVE)

    # Decision 1: a `rclcpp::` alias resolving to a `nros::` type correlates
    # `same` on NAME -- and the row says the shape underneath is ours, because
    # `surface` rides along. An alias contributes ONE key and no members, so
    # this cannot make the measurement rosier than it is: the known defect
    # `rclcpp::Publisher<T>::SharedPtr` is still not a row.
    alias_ours = correlate.flatten(
        [{"kind": "alias", "qual": "rclcpp::Publisher", "name": "Publisher",
          "type": "nros::Publisher<M>", "surface": PORTED, "std_only": True}],
        "c++", "ours")
    alias_rows = correlate.compare(
        alias_ours,
        correlate.flatten(
            [{"kind": "type", "qual": "rclcpp::Publisher", "name": "Publisher",
              "members": []}],
            "c++", "theirs"),
        "c++")
    check("a shim alias correlates on name",
          {r["key"]: r["bucket"] for r in alias_rows}.get("Publisher"), "same")
    check("a shim alias says whose shape it is",
          alias_ours["Publisher"]["surface"], PORTED)
    check("a shim alias contributes no members", sorted(alias_ours), ["Publisher"])

    # The marks must SURVIVE `flatten`. They did not before: `std_only` was set
    # on the record and dropped one call later, so it had no consumer anywhere.
    both = correlate.flatten(
        [{"kind": "type", "qual": "nros::Node", "name": "Node",
          "members": [{"name": "spin", "params": [], "ret": "", "template": []}]},
         {"kind": "type", "qual": "rclcpp::Node", "name": "Node",
          "surface": PORTED, "std_only": True,
          "members": [{"name": "spin", "params": [], "ret": "", "template": []},
                      {"name": "pump", "params": [], "ret": "", "template": []}]}],
        "c++", "ours")
    check("a key both surfaces declare is native", both["Node"]["surface"], NATIVE)
    check("a key only the shim declares is ported",
          both["Node::pump"]["surface"], PORTED)
    check("std_only is an AND over the records that merged",
          both["Node::spin"]["std_only"], False)
    check("std_only survives on a shim-only item",
          both["Node::pump"]["std_only"], True)

    # Decision 2: two surfaces, not one. The merge is LOSSY -- an agreeing
    # overload from the shim turns a real `systematic` into `same` -- so the
    # native answer has to be re-correlated, never derived from the merged row.
    theirs_two = correlate.flatten(
        [{"kind": "type", "qual": "rclcpp::Node", "name": "Node",
          "members": [{"name": "create_publisher",
                       "params": [{"type": "const std::string &"}],
                       "ret": "", "template": []}]}],
        "c++", "theirs")
    native_only = correlate.flatten(
        [{"kind": "type", "qual": "nros::Node", "name": "Node",
          "members": [{"name": "create_publisher",
                       "params": [{"type": "const char *"}, {"type": "uint8_t"}],
                       "ret": "", "template": []}]}],
        "c++", "ours")
    merged = correlate.flatten(
        [{"kind": "type", "qual": "nros::Node", "name": "Node",
          "members": [{"name": "create_publisher",
                       "params": [{"type": "const char *"}, {"type": "uint8_t"}],
                       "ret": "", "template": []}]},
         {"kind": "type", "qual": "rclcpp::Node", "name": "Node",
          "surface": PORTED,
          "members": [{"name": "create_publisher",
                       "params": [{"type": "const std::string &"}],
                       "ret": "", "template": []}]}],
        "c++", "ours")
    nb = {r["key"]: r["bucket"]
          for r in correlate.compare(native_only, theirs_two, "c++")}
    pb = {r["key"]: r["bucket"]
          for r in correlate.compare(merged, theirs_two, "c++")}
    check("the shim can mask a native divergence",
          (nb.get("Node::create_publisher"), pb.get("Node::create_publisher")),
          ("differs", "same"))

    # `surface_counts` must report BOTH, and must not count a shim-only row
    # against the native surface it does not exist on.
    ported_c, native_c = surface_counts([
        {"key": "A", "bucket": "same", "native_bucket": "arity-only"},
        {"key": "B", "bucket": "ours-only", "native_bucket": None},
    ])
    check("both surfaces are counted",
          (ported_c, native_c),
          ({"same": 1, "ours-only": 1}, {"arity-only": 1}))

    # And the gate must be selectable per surface, or `--check` silently starts
    # gating rows the ledger was never written against.
    gled = {"cpp:X": {"verdict": "gap", "why": "x"}}
    grows = [{"key": "X", "bucket": "differs", "native_bucket": "differs"},
             {"key": "Y", "bucket": "ours-only", "native_bucket": None},
             {"key": "Z", "bucket": "same", "native_bucket": "theirs-only"}]
    check("the native gate ignores a shim-only row",
          gate_rows(gled, "cpp", grows, "native_bucket"),
          [("cpp", "theirs-only", "Z")])
    check("the ported gate sees it",
          gate_rows(gled, "cpp", grows, "bucket"),
          [("cpp", "ours-only", "Y")])

    # ------------------------------------------- phase-428 W6 remainder
    # The return-type comparison, and its promotion from a note to a verdict.
    # Both halves get a LIVE negative control, because the first version of
    # this feature had neither and was inert in every language for a week:
    # `_ret_of` read `item["ret"]`, a field `flatten` does not write (it stores
    # the return type per OVERLOAD), so it answered None for all 323 `same`
    # rows and the note fired zero times while reading as landed.
    def _pair(ours_ret, theirs_ret):
        mk = lambda ret, side: correlate.flatten(  # noqa: E731
            [{"kind": "type", "qual": "nros::P" if side == "ours" else "rclcpp::P",
              "name": "P",
              "members": [{"name": "f", "params": [], "ret": ret, "template": []}]}],
            "c++", side)
        return correlate.compare(mk(ours_ret, "ours"), mk(theirs_ret, "theirs"), "c++")

    rd = {r["key"]: (r.get("detail") or {}) for r in _pair("Result", "void")}
    check("a differing return type is SEEN",
          rd.get("P::f", {}).get("ret_differs"), True)
    check("and it is reported both ways round",
          (rd["P::f"].get("theirs_ret"), rd["P::f"].get("ours_ret")),
          ("void", "Result"))
    agree = {r["key"]: (r.get("detail") or {}) for r in _pair("void", "void")}
    check("an AGREEING return type raises nothing",
          bool(agree.get("P::f", {}).get("ret_differs")), False)
    # A spelling is not a difference: `_Bool`/`bool` and the two `int64_t`
    # typedefs are normalised, and 10 of the 11 C rows were spurious without it.
    for ours_ret, theirs_ret, why in (
            ("bool", "_Bool", "_Bool is bool"),
            ("int64_t", "rcl_time_point_value_t", "time_point_value_t is int64_t"),
            ("int64_t", "rcl_duration_value_t", "duration_value_t is int64_t")):
        spelled = {r["key"]: (r.get("detail") or {}) for r in _pair(ours_ret, theirs_ret)}
        check("a spelling is not a divergence (%s)" % why,
              bool(spelled.get("P::f", {}).get("ret_differs")), False)

    # The promotion: a `same` row whose return type differs is GATED, and one
    # whose return type agrees is still exempt.
    retrows = [
        {"key": "R", "bucket": "same", "native_bucket": "same",
         "detail": {"ret_differs": True, "ours_ret": "Result", "theirs_ret": "void"},
         "native_detail": {"ret_differs": True, "ours_ret": "Result",
                           "theirs_ret": "void"}},
        {"key": "S", "bucket": "same", "native_bucket": "same",
         "detail": None, "native_detail": None},
    ]
    check("a same row with a differing return type is gated",
          gate_rows({}, "cpp", retrows, "native_bucket"),
          [("cpp", "same:ret", "R")])
    check("a ledger row answers it",
          gate_rows({"cpp:R": {"verdict": "divergence", "why": "x"}},
                    "cpp", retrows, "native_bucket"),
          [])
    # The two surfaces disagree here as elsewhere: a shim overload can make the
    # ported return type agree while the native one still differs. The native
    # gate must read the NATIVE detail, or it gates on a comparison made
    # against a different set of overloads.
    split = [{"key": "T", "bucket": "same", "native_bucket": "same",
              "detail": None,
              "native_detail": {"ret_differs": True, "ours_ret": "Result",
                                "theirs_ret": "void"}}]
    check("the native gate reads the native return types",
          (gate_rows({}, "cpp", split, "native_bucket"),
           gate_rows({}, "cpp", split, "bucket")),
          ([("cpp", "same:ret", "T")], []))

    # ---------------------------------------------------------------- W0.b
    # RFC-0089's four dispositions.
    check("the four dispositions are RFC-0089's",
          set(DISPOSITIONS),
          {"adopt", "adopt-bounded", "refuse-loud", "absent"})
    for good in DISPOSITIONS:
        if validate_ledger({"cpp:A": {"verdict": "declined", "why": "x",
                                      "disposition": good}}):
            failures.append("validate_ledger rejected disposition %r" % good)
    if not any("unknown disposition" in c for c in validate_ledger(
            {"cpp:A": {"verdict": "declined", "why": "x",
                       "disposition": "adopt-ish"}})):
        failures.append("a typo'd disposition was accepted")
    # OPTIONAL, and that is load-bearing until phase-417 W-M2: a required field
    # would fail every `declined` row in the tree the day it landed, and would
    # break whoever is mid-edit on the correction track.
    if validate_ledger({"cpp:A": {"verdict": "declined", "why": "x"}}):
        failures.append("a row without a disposition was rejected; W-M2 turns "
                        "that on, not W0.b")
    check("undisposed finds a declined row with no disposition",
          undisposed({"cpp:A": {"verdict": "declined", "why": "x"},
                      "cpp:B": {"verdict": "declined", "why": "x",
                                "disposition": "refuse-loud"},
                      "cpp:C": {"verdict": "gap", "why": "x"}}),
          ["cpp:A"])

    # ------------------------------------------------------------- W6 (428)
    # The OTHER half of `--require-disposition`: a `divergence` whose SHAPE
    # corresponds. The negative control runs here, on the normal path, because
    # the mutation this gate exists to catch is a row that stays silent.
    #
    # Four planted rows, one per arm of the rule:
    #   S  `divergence` + `same`  and no disposition  -> MUST be reported
    #   D  `divergence` + `differs`, no disposition   -> must NOT be (the
    #      compiler already points at a shape difference; requiring a
    #      disposition on all 890 `divergence` rows is how a gate gets
    #      switched off)
    #   P  `divergence` + `same`  WITH a disposition  -> must NOT be
    #   G  `gap`        + `same`, no disposition      -> must NOT be (verdict
    #      is not `divergence`)
    sled = {
        "cpp:S": {"verdict": "divergence", "why": "x"},
        "cpp:D": {"verdict": "divergence", "why": "x"},
        "cpp:P": {"verdict": "divergence", "why": "x", "disposition": "adopt"},
        "cpp:G": {"verdict": "gap", "why": "x"},
    }
    srows = [{"key": "S", "bucket": "same"},
             {"key": "D", "bucket": "differs"},
             {"key": "P", "bucket": "same"},
             {"key": "G", "bucket": "same"}]
    check("a same-shaped divergence with no disposition is caught",
          same_shaped_divergences(sled, "cpp", srows), ["cpp:S"])
    # The same planting, ONE row at a time, so a pass cannot come from another
    # row's presence -- `["cpp:S"]` above would also hold if `D` were dropped
    # for the wrong reason.
    for key, want in (("S", ["cpp:S"]), ("D", []), ("P", []), ("G", [])):
        got = same_shaped_divergences(
            {"cpp:" + key: sled["cpp:" + key]}, "cpp",
            [r for r in srows if r["key"] == key])
        check("planted %s alone" % key, got, want)
    # A member inherits its TYPE's verdict only when the buckets agree, and the
    # key REPORTED is the type's -- that is the row a disposition gets written
    # on. Both halves are planted: `T::m` inherits, `U::m` does not because the
    # type sits in a different bucket.
    iled = {"cpp:T": {"verdict": "divergence", "why": "x"},
            "cpp:U": {"verdict": "divergence", "why": "x"}}
    irows = [{"key": "T", "bucket": "same"}, {"key": "T::m", "bucket": "same"},
             {"key": "U", "bucket": "differs"}, {"key": "U::m", "bucket": "same"}]
    check("an inherited member reports its type's ledger key",
          same_shaped_divergences(iled, "cpp", irows), ["cpp:T"])

    # ------------------------------------------------------------- Q1 (428)
    # A refusal is a DECLARATION, so a refuse-loud subject must be on our side.
    # Four planted rows, one per arm:
    #   R  refuse-loud + theirs-only  -> MUST be reported
    #   A  absent      + theirs-only  -> must NOT be (that is the honest label)
    #   L  refuse-loud + same         -> must NOT be (the refusal is a declaration
    #      and correlates `same` by design -- `cpp:NodeOptions`)
    #   O  refuse-loud + ours-only    -> must NOT be (`enable_logger_service`,
    #      declared here, absent from the recorded Humble surface)
    rled = {
        "cpp:R": {"verdict": "declined", "why": "x", "disposition": "refuse-loud"},
        "cpp:A": {"verdict": "declined", "why": "x", "disposition": "absent"},
        "cpp:L": {"verdict": "divergence", "why": "x", "disposition": "refuse-loud"},
        "cpp:O": {"verdict": "declined", "why": "x", "disposition": "refuse-loud"},
    }
    rrows = [{"key": "R", "bucket": "theirs-only"},
             {"key": "A", "bucket": "theirs-only"},
             {"key": "L", "bucket": "same"},
             {"key": "O", "bucket": "ours-only"}]
    check("a refuse-loud row on a theirs-only key is caught",
          misdeclared_refusals(rled, "cpp", rrows), ["cpp:R"])
    for key, want in (("R", ["cpp:R"]), ("A", []), ("L", []), ("O", [])):
        got = misdeclared_refusals({"cpp:" + key: rled["cpp:" + key]}, "cpp",
                                   [r for r in rrows if r["key"] == key])
        check("planted refusal %s alone" % key, got, want)
    # Inheritance: a theirs-only MEMBER of a refuse-loud theirs-only TYPE
    # inherits the refusal and is reported under its OWN key -- the type's
    # refusal may be real, and the row to write is the member's `absent`.
    check("an inherited refuse-loud on a theirs-only member names the member",
          misdeclared_refusals(
              {"cpp:V": {"verdict": "declined", "why": "x", "disposition": "refuse-loud"}},
              "cpp", [{"key": "V", "bucket": "theirs-only"},
                      {"key": "V::m", "bucket": "theirs-only"}]),
          ["cpp:V", "cpp:V::m"])

    # phase-515 P3 -- the mirror: an `absent` row on a key OUR side declares
    # tells the user "no member named" about a name that compiles.
    #   X  absent + same        -> MUST be reported (with its bucket)
    #   Y  absent + systematic  -> MUST be reported
    #   A  absent + theirs-only -> must NOT be (the honest label)
    #   D  divergence, no disposition + same -> must NOT be (not an absence)
    #   M  member of an `absent` TYPE, member `same`, no own row -> must NOT be
    #      (an inherited verdict is checked on the type's own key)
    aled = {
        "cpp:X": {"verdict": "declined", "why": "x", "disposition": "absent"},
        "cpp:Y": {"verdict": "declined", "why": "x", "disposition": "absent"},
        "cpp:A": {"verdict": "declined", "why": "x", "disposition": "absent"},
        "cpp:D": {"verdict": "divergence", "why": "x"},
        "cpp:T": {"verdict": "declined", "why": "x", "disposition": "absent"},
    }
    arows = [{"key": "X", "bucket": "same"}, {"key": "Y", "bucket": "systematic"},
             {"key": "A", "bucket": "theirs-only"}, {"key": "D", "bucket": "same"},
             {"key": "T", "bucket": "theirs-only"}, {"key": "T::m", "bucket": "same"}]
    check("an absent row on a declared key is caught, bucket named",
          misdeclared_absences(aled, "cpp", arows),
          ["cpp:X  (same)", "cpp:Y  (systematic)"])

    # phase-444 / issue 1463: a `gap` on a subject OUR side declares is a
    # closed gap unless its `owed` witness is still in the tree. The
    # disposition decides NOTHING -- the first version exempted every
    # dispositioned gap and so could flag none. Planted as SHARD FILES and read
    # back through `load_ledger`, and decided by `closed_gap_findings`, the
    # function `--check` calls -- so this is the gate's own property, checked
    # on every run, not a sibling of it asserted once.
    #   S  gap, same, adopt-bounded, no owed       -> RED (1463's own case)
    #   O  gap, ours-only, adopt-bounded, no owed  -> RED (init_with_args' reach)
    #   Y  gap, systematic, no disposition, no owed -> RED
    #   C  gap, same, owed, witness text GONE       -> RED (the work landed)
    #   F  gap, same, owed, witness FILE gone       -> RED
    #   W  gap, same, owed, witness present         -> green (behaviour owed)
    #   T  gap, theirs-only, no owed                -> green (still absent)
    #   N  gap, theirs-only natively, same through the shim -> green
    #   D  divergence, same                         -> green (not a gap)
    with tempfile.TemporaryDirectory() as plant:
        shard_dir = os.path.join(plant, "ledger")
        tree = os.path.join(plant, "tree")
        os.makedirs(shard_dir)
        os.makedirs(os.path.join(tree, "src"))
        with open(os.path.join(tree, "src", "w.rs"), "w") as fh:
            fh.write('pub const REFUSE: &str = "nothing parses --ros-args yet";\n')

        def owed(file, text):
            return {"what": "the parse", "witness": {"file": file, "text": text}}

        ledger_files.write_rows(shard_dir, "init", {
            "c:S": {"verdict": "gap", "why": "LANDED. FIXED. still owed: x",
                    "disposition": "adopt-bounded"},
            "c:O": {"verdict": "gap", "why": "x", "disposition": "adopt-bounded"},
            "c:Y": {"verdict": "gap", "why": "x"},
            "c:C": {"verdict": "gap", "why": "x", "disposition": "adopt-bounded",
                    "owed": owed("src/w.rs", "a refusal the fix deleted")},
            "c:F": {"verdict": "gap", "why": "x", "disposition": "adopt",
                    "owed": owed("src/gone.rs", "anything")},
            "c:W": {"verdict": "gap", "why": "x", "disposition": "adopt-bounded",
                    "owed": owed("src/w.rs", "nothing parses --ros-args yet")},
            "c:T": {"verdict": "gap", "why": "x"},
            "c:N": {"verdict": "gap", "why": "x"},
            "c:D": {"verdict": "divergence", "why": "x"},
        }, doc=["planted by api-parity --self-test (issue 1463)"])
        planted_ledger = load_ledger(shard_dir)
        check("the planted gap shard is structurally valid",
              validate_ledger(planted_ledger), [])
        planted_rows = [{"key": "S", "bucket": "same"},
                        {"key": "O", "bucket": "ours-only"},
                        {"key": "Y", "bucket": "systematic"},
                        {"key": "C", "bucket": "same"},
                        {"key": "F", "bucket": "same"},
                        {"key": "W", "bucket": "same"},
                        {"key": "T", "bucket": "theirs-only"},
                        {"key": "N", "bucket": "same", "native_bucket": "theirs-only"},
                        {"key": "D", "bucket": "same"}]
        check("a closed gap is RED whatever its disposition (issue 1463)",
              [k for k, _ in closed_gap_findings(
                  planted_ledger, [("c", planted_rows)], root=tree)],
              ["c:C", "c:F", "c:O", "c:S", "c:Y"])

    check("`owed` is refused on a verdict other than gap",
          validate_owed("c:X", {"verdict": "divergence", "why": "x",
                                "owed": {"what": "y",
                                         "witness": {"file": "a", "text": "b"}}}) != [],
          True)
    check("`owed` needs a witness file and text",
          len(validate_owed("c:X", {"verdict": "gap", "why": "x",
                                    "owed": {"what": "y", "witness": {"file": ""}}})),
          2)
    check("`owed.witness.file` may not leave the checkout",
          validate_owed("c:X", {"verdict": "gap", "why": "x",
                                "owed": {"what": "y",
                                         "witness": {"file": "../x", "text": "b"}}}) != [],
          True)
    # And the real ledger's witnesses must be in the real tree -- this half
    # needs no correlation, so it is checked on the fast line too.
    for key, reason in broken_witnesses(load_ledger()):
        failures.append("ledger %s: %s -- the gap may have closed (issue 1463)"
                        % (key, reason))

    # issue 1637: an `adopt-bounded` row names where its envelope is WRITTEN,
    # and the text must be there. Planted as a SHARD FILE through
    # `load_ledger`, decided by `envelope_findings` -- the function the real
    # ledger goes through two lines below -- so the negative controls are the
    # gate's own property, not a sibling's.
    #   N  adopt-bounded, no envelope, NOT baselined   -> RED (the ratchet: a new
    #                                                   unwitnessed row)
    #   B  adopt-bounded, no envelope, baselined       -> green (grandfathered)
    #   G  adopt-bounded, envelope present             -> green
    #   X  adopt-bounded, envelope text GONE           -> RED (1637's own case:
    #                                                   the row cites a bound the
    #                                                   code does not state)
    #   F  adopt-bounded, envelope FILE gone           -> RED
    #   S  adopt-bounded, envelope AND baselined       -> RED (stale baseline)
    #   M  adopt, baselined                            -> RED (stale baseline)
    #   Z  baselined, no such row                      -> RED (stale baseline)
    #   A  adopt, no envelope                          -> green (not bounded)
    with tempfile.TemporaryDirectory() as plant:
        shard_dir = os.path.join(plant, "ledger")
        tree = os.path.join(plant, "tree")
        os.makedirs(shard_dir)
        os.makedirs(os.path.join(tree, "include"))
        with open(os.path.join(tree, "include", "q.h"), "w") as fh:
            fh.write("/* history depth is capped at 16 samples on every target */\n")

        def env(file, text):
            return {"file": file, "text": text}

        stated = env("include/q.h", "capped at 16 samples")
        ledger_files.write_rows(shard_dir, "qos", {
            "cpp:N": {"verdict": "divergence", "why": "x",
                      "disposition": "adopt-bounded"},
            "cpp:B": {"verdict": "divergence", "why": "x",
                      "disposition": "adopt-bounded"},
            "cpp:G": {"verdict": "divergence", "why": "x",
                      "disposition": "adopt-bounded", "envelope": stated},
            "cpp:X": {"verdict": "divergence", "why": "stated on to_facade",
                      "disposition": "adopt-bounded",
                      "envelope": env("include/q.h", "stated on to_facade")},
            "cpp:F": {"verdict": "declined", "why": "x",
                      "disposition": "adopt-bounded",
                      "envelope": env("include/gone.h", "anything")},
            "cpp:S": {"verdict": "divergence", "why": "x",
                      "disposition": "adopt-bounded", "envelope": stated},
            "cpp:M": {"verdict": "divergence", "why": "x", "disposition": "adopt"},
            "cpp:A": {"verdict": "divergence", "why": "x", "disposition": "adopt"},
        }, doc=["planted by api-parity --self-test (issue 1637)"])
        planted_ledger = load_ledger(shard_dir)
        check("the planted envelope shard is structurally valid",
              validate_ledger(planted_ledger), [])
        check("an unwitnessed, broken or stale envelope is RED (issue 1637)",
              [k for k, _ in envelope_findings(
                  planted_ledger, {"cpp:B", "cpp:S", "cpp:M", "cpp:Z"}, root=tree)],
              ["cpp:F", "cpp:M", "cpp:N", "cpp:S", "cpp:X", "cpp:Z"])
        # The baseline parser is the other half of the ratchet: a parse that
        # returned everything would silently grandfather every new row.
        bl = os.path.join(plant, "baseline.txt")
        with open(bl, "w") as fh:
            fh.write("# header\n\ncpp:B\n  # indented comment\ncpp:S  \n")
        check("the envelope baseline parses rows, skips comments and blanks",
              read_envelope_baseline(bl), {"cpp:B", "cpp:S"})

    check("`envelope` is refused on a disposition other than adopt-bounded",
          validate_envelope("c:X", {"verdict": "divergence", "why": "x",
                                    "disposition": "adopt",
                                    "envelope": {"file": "a", "text": "b"}}) != [],
          True)
    check("`envelope` needs a file and text",
          len(validate_envelope("c:X", {"verdict": "divergence", "why": "x",
                                        "disposition": "adopt-bounded",
                                        "envelope": {"file": ""}})),
          2)
    check("`envelope.file` may not leave the checkout",
          validate_envelope("c:X", {"verdict": "divergence", "why": "x",
                                    "disposition": "adopt-bounded",
                                    "envelope": {"file": "/etc/x", "text": "b"}}) != [],
          True)
    # A witness must be in a file a FRESH CLONE has. In the real checkout an
    # initialised submodule's file passes `isfile` and is still refused.
    if _tracked_files(ROOT) is not None:
        sub = next((line.split("=", 1)[1].strip() for line in
                    open(os.path.join(ROOT, ".gitmodules"), encoding="utf8")
                    if line.strip().startswith("path")), None)
        if sub and os.path.isdir(os.path.join(ROOT, sub)):
            inner = next((os.path.join(sub, n) for n in sorted(os.listdir(
                os.path.join(ROOT, sub))) if os.path.isfile(os.path.join(ROOT, sub, n))),
                None)
            if inner:
                check("an initialised submodule's file is not a clone's file",
                      "not a tracked file" in (witness_missing(
                          {"file": inner, "text": ""}) or ""), True)

    # And the real ledger: every envelope in the tree, the ratchet held.
    for key, reason in envelope_findings(load_ledger(), read_envelope_baseline()):
        failures.append("ledger %s: %s (issue 1637; SCHEMA.md \"envelope\", "
                        "baseline %s)" % (key, reason,
                                         os.path.relpath(ENVELOPE_BASELINE, ROOT)))

    # The inverse: every refusal MESSAGE the headers define must be cited by
    # some row, whatever its disposition. Planted both ways, and the reader
    # pinned on a header shape so a `#define` that moves or gains spaces does
    # not silently empty the list (an empty list makes the gate vacuously green).
    check("an uncited refusal macro is reported",
          unreferenced_refusals(
              {"cpp:X": {"verdict": "declined", "why": "see NROS_RCLCPP_REFUSE_ONE",
                         "disposition": "refuse-loud"}},
              {"NROS_RCLCPP_REFUSE_ONE", "NROS_RCLCPP_REFUSE_TWO"}),
          ["NROS_RCLCPP_REFUSE_TWO"])
    # phase-515 W0 -- quoted signatures. The mutation each case pins: the
    # `rust:Publisher::publish` row that described a dropped buffer argument.
    _sig_index = signature_arities([
        {"qual": "nros::EmbeddedPublisher", "kind": "type", "members": [
            {"name": "publish", "params": [{"name": "self", "default": False},
                                           {"name": "msg", "default": False}]}]},
        {"qual": "rclcpp_action::create_server", "kind": "function", "params": [
            {"name": "node", "default": False}, {"name": "name", "default": False},
            {"name": "options", "default": True}]},
    ])
    _sig_row = lambda why, **kw: {"x:k": dict({"verdict": "divergence", "why": why}, **kw)}
    check("a quote with an argument the API dropped is reported",
          [k for k, _ in misquoted_signatures(
              _sig_row("ours is `publish(&self, msg: &M, buf: &mut [u8])`"), _sig_index)],
          ["x:k"])
    check("a quote matching the live arity is not reported, self written or omitted",
          misquoted_signatures(_sig_row("`EmbeddedPublisher::publish(&self, msg)` and "
                                        "`publish(msg)`"), _sig_index), [])
    check("a defaulted parameter may be left out of a quote",
          misquoted_signatures(_sig_row("`create_server(node, name)`"), _sig_index), [])
    check("empty parens NAME a function and an unknown name is not judged",
          misquoted_signatures(_sig_row("`publish()` and `gone(a, b, c)`"), _sig_index), [])
    check("a quote listed in retired_quotes is history, not a claim",
          misquoted_signatures(_sig_row("it was `publish(&self, msg, buf)`",
                                        retired_quotes=["publish(&self, msg, buf)"]),
                               _sig_index), [])
    check("a retired_quotes entry the prose no longer contains is reported",
          [k for k, _ in misquoted_signatures(
              _sig_row("nothing quoted", retired_quotes=["publish(a, b, c)"]), _sig_index)],
          ["x:k"])
    # phase-515 W0.b -- retired NAMES. The mutation: a row still describing the
    # pre-phase-487 `nros_service_take_request_raw` as the live spelling.
    _known = {"rclc_polling_service_take_request_raw", "nros_params", "rcl_node_fini",
              "Parameter", "rclcpp", "Node", "get_node_names", "action_client_get_options"}
    check("a C-prefixed name that exists nowhere is reported",
          [k for k, _ in unresolved_names(
              _sig_row("ours is `nros_service_take_request_raw`"), _known)], ["x:k"])
    check("a live name, a crate path and a call are not reported",
          unresolved_names(_sig_row("`rclc_polling_service_take_request_raw`, "
                                    "`nros_params::Parameter`, `rcl_node_fini(n)`"),
                           _known), [])
    # phase-515 W0.c -- the same for C++ and Rust names. The mutation: a row
    # still calling the node handle `NodeCtx`, folded onto `Node` in phase-483.
    check("an unprefixed C++/Rust name that exists nowhere is reported, bare or in a path",
          [r.split("`")[1] for _, r in unresolved_names(
              _sig_row("`NodeCtx`, `rclcpp::NodeCtx::get_node_names`, `gone_x`, "
                       "`Gone`, `gone()`"), _known)],
          ["NodeCtx", "rclcpp::NodeCtx::get_node_names", "gone_x", "Gone", "gone"])
    check("a live path, a lone lowercase word, a commit, an external name are not reported",
          unresolved_names(_sig_row("`rclcpp::Node::get_node_names`, `&Node`, `epoll`, "
                                    "`fa61bde7a`, `std::runtime_error`, `rcutils_log`, "
                                    "`lifecycle_msgs::msg::Transition`, `__cxa_pure_virtual`"),
                           _known), [])
    check("a leading-underscore span is a suffix, a both-ends one an infix",
          unresolved_names(_sig_row("`_get_options`, `_client_get_`, `get_node_`"), _known), [])
    check("a suffix or infix no live name carries is reported",
          [k for k, _ in unresolved_names(_sig_row("`_get_gone`"), _known)]
          + [k for k, _ in unresolved_names(_sig_row("`_gone_`"), _known)], ["x:k", "x:k"])
    check("a C ledger key's dropped prefix resolves an unqualified name",
          unresolved_names(_sig_row("`polling_service_take_request_raw`"), _known), [])
    check("a foreign name is not reported, and a live one listed as foreign is",
          [r.split("`")[3] for _, r in unresolved_names(
              _sig_row("rcl's `result_timeout` and our `Node`",
                       foreign_names=["result_timeout", "Node"]), _known)], ["Node"])
    check("a row carrying `retired` is history throughout",
          unresolved_names({"x:k": {"why": "`NodeCtx`", "retired": "deleted"}}, _known), [])
    check("a ledger field a row cites is live",
          unresolved_names({"x:k": {"why": "see `their_rename`", "their_rename": {}}},
                           _known), [])
    check("a retired path segment covers every path through it",
          unresolved_names(_sig_row("it was `NodeCtx` until phase-483, and "
                                    "`NodeCtx::get_node_names` with it",
                                    retired_names=["NodeCtx"]), _known), [])
    check("a wildcard span is a prefix: live if some name begins with it",
          unresolved_names(_sig_row("the `rclc_polling_service_*` family and "
                                    "`rcl_node_{init,fini}`"), _known), [])
    check("a wildcard span no live name begins with is reported",
          [k for k, _ in unresolved_names(_sig_row("the `nros_service_*` family"), _known)],
          ["x:k"])
    check("a name listed in retired_names is history, not a claim",
          unresolved_names(_sig_row("renamed from `nros_service_take_request_raw`",
                                    retired_names=["nros_service_take_request_raw"]),
                           _known), [])
    check("a retired_names entry the prose no longer names is reported",
          [k for k, _ in unresolved_names(
              _sig_row("nothing", retired_names=["nros_gone"]), _known)], ["x:k"])
    check("a retired_names entry that exists is reported",
          [k for k, _ in unresolved_names(
              _sig_row("`rcl_node_fini`", retired_names=["rcl_node_fini"]), _known)],
          ["x:k"])
    check("a cited refusal macro is not reported, whatever the row's disposition",
          unreferenced_refusals(
              {"cpp:X": {"verdict": "divergence", "why": "NROS_RCLCPP_REFUSE_ONE at :1",
                         "disposition": "adopt-bounded"}},
              {"NROS_RCLCPP_REFUSE_ONE"}),
          [])
    check("refusal macros are read from a #define, with or without spacing",
          REFUSAL_MACRO_RE.findall(
              "#define NROS_RCLCPP_REFUSE_A \\\n  \"x\"\n"
              "  #  define NROS_RCLCPP_REFUSE_B(x) y\n"
              "// #define NROS_RCLCPP_REFUSE_C\n"
              "#define NROS_RCLCPP_ABORT_FAILED_CREATE \"z\"\n"),
          ["NROS_RCLCPP_REFUSE_A", "NROS_RCLCPP_REFUSE_B"])
    if os.path.isdir(CPP_INCLUDE_DIR) and not refusal_macros():
        failures.append("refusal_macros() found nothing under nros-cpp/include -- "
                        "the reader is broken, and an empty list is a vacuous green")

    # `_ret_of` takes the FLATTENED ITEM, whose return types live one level
    # down under `overloads`. Pinned because getting it wrong is SILENT: it was
    # called with the item, always answered None, and the `same:ret` branch it
    # gates could not fire on any of the three surfaces.
    check("_ret_of unwraps overloads",
          correlate._ret_of({"key": "X", "kind": "method",
                             "overloads": [{"params": [], "ret": "Result"}]}),
          "Result")
    check("_ret_of refuses a disagreeing overload set",
          correlate._ret_of({"key": "X", "kind": "method",
                             "overloads": [{"params": [], "ret": "Result"},
                                           {"params": [], "ret": "void"}]}),
          None)
    _rows = correlate.compare(
        {"f": {"key": "f", "kind": "function", "qual": "f",
               "overloads": [{"params": [], "ret": "nros::Result"}]}},
        {"f": {"key": "f", "kind": "function", "qual": "f",
               "overloads": [{"params": [], "ret": "void"}]}},
        "c++")
    check("a return-only difference is same:ret",
          (_rows[0]["bucket"], bool((_rows[0]["detail"] or {}).get("ret_differs"))),
          ("same", True))
    _same = correlate.compare(
        {"f": {"key": "f", "kind": "function", "qual": "f",
               "overloads": [{"params": [], "ret": "nros::Result"}]}},
        {"f": {"key": "f", "kind": "function", "qual": "f",
               "overloads": [{"params": [], "ret": "rclcpp::Result"}]}},
        "c++")
    check("a namespace-only return spelling is not a difference",
          _same[0]["detail"], None)

    # Editions: a scoped row is outside the ledger for any other edition, and
    # `editions` itself is validated (a typo'd edition would scope a row out
    # of every comparison, which is a silent delete).
    _rows = {"cpp:A": {"verdict": "gap", "why": "w", "editions": ["jazzy"]},
             "cpp:B": {"verdict": "gap", "why": "w"},
             "cpp:C": {"verdict": "gap", "why": "w", "editions": ["humble"]}}
    check("a jazzy row is outside the humble ledger",
          sorted(ledger_for_edition(_rows, "humble")), ["cpp:B", "cpp:C"])
    check("a humble row is outside the jazzy ledger",
          sorted(ledger_for_edition(_rows, "jazzy")), ["cpp:A", "cpp:B"])
    for _eds, _ok in ((["jazzy"], True), (["kilted"], False), ([], False),
                      (["humble", "jazzy"], False), ("jazzy", False)):
        _p = validate_ledger({"cpp:X": {"verdict": "gap", "why": "w", "editions": _eds}})
        check("editions=%r accepted" % (_eds,), not _p, _ok)
    check("the default edition reads the unscoped surface path",
          theirs_path("cpp", DEFAULT_EDITION), os.path.join(SURFACE_DIR, "rclcpp.json"))
    check("a later edition reads its own surface directory",
          theirs_path("cpp", "jazzy"), os.path.join(SURFACE_DIR, "jazzy", "rclcpp.json"))

    failures.extend(extract_rust.self_test())
    failures.extend(public_surface.self_test())
    failures.extend(signature_rules.self_test())
    failures.extend(topics.self_test())

    for f in failures:
        print("FAIL " + f, file=sys.stderr)
    print("self-test: %d checks failed" % len(failures))
    return 1 if failures else 0


# Issue 1626 -- the exit status for "could not reach crates.io", distinct from
# 1 (an unledgered difference) so a reader of the gate's rc can tell them apart.
REGISTRY_UNREACHABLE_RC = 75  # EX_TEMPFAIL


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--lang", action="append", choices=LANGS, help="default: all three")
    ap.add_argument("--show", action="append", default=None,
                    help="buckets: same, arity-only, systematic, differs, ours-only, theirs-only, all")
    ap.add_argument("--check", action="store_true", help="exit non-zero on an unledgered difference")
    ap.add_argument("--check-ported", action="store_true",
                    help="also gate the ported-file surface (rclcpp_compat.hpp); "
                         "phase-417 W-M2 makes this the default")
    ap.add_argument("--require-disposition", action="store_true",
                    help="with --check, fail when a `declined` row -- or a "
                         "`divergence` row whose shape corresponds, so the "
                         "compiler says nothing -- carries no RFC-0089 "
                         "disposition; phase-417 W-M2 makes this the default")
    ap.add_argument("--suggest-renames", action="store_true",
                    help="pair unmatched names by similarity (suggestions, never findings)")
    ap.add_argument("--include-internal", action="store_true",
                    help="do not filter the ROS 2 side down to public API")
    ap.add_argument("--grep", metavar="REGEX",
                    help="list only rows whose key matches; the summary counts stay whole-lane")
    ap.add_argument("--topic", choices=topics.NAMES,
                    help="one stage's rows, in every language")
    ap.add_argument("--by-topic", action="store_true",
                    help="how many decisions each stage still needs, per language")
    ap.add_argument("--refresh", action="store_true", help="re-derive the ROS 2 side and record it")
    ap.add_argument("--ros-prefix", default=os.environ.get("ROS_PREFIX", "/opt/ros/humble"))
    ap.add_argument("--edition", choices=EDITIONS + ("all",), default=DEFAULT_EDITION,
                    help="upstream edition to compare against (default humble); `all` "
                         "compares every recorded edition with one extraction of ours")
    ap.add_argument("--rclc", help="path to a ros2/rclc checkout (for --refresh --lang c)")
    ap.add_argument("--rclrs", help="path to the rclrs crate (for --refresh --lang rust)")
    ap.add_argument("--self-test", action="store_true")
    args = ap.parse_args()

    if args.self_test:
        return self_test()
    # Always, not only behind the flag (phase-472 W9): a negative control
    # nobody runs decays into a comment. Quiet on success.
    with contextlib.redirect_stdout(io.StringIO()) as _selftest_out:
        _selftest_rc = self_test()
    if _selftest_rc:
        sys.stdout.write(_selftest_out.getvalue())
        return _selftest_rc

    langs = args.lang or list(LANGS)
    editions = list(EDITIONS) if args.edition == "all" else [args.edition]
    if args.refresh:
        if len(editions) != 1:
            ap.error("--refresh records ONE edition")
        global EDITION
        EDITION = editions[0]
        refresh(langs, args.ros_prefix, args.rclc, args.rclrs)
        return 0

    show = set(args.show or ["differs", "arity-only", "systematic",
                             "ours-only", "theirs-only"])
    if args.by_topic:
        with gate_scratch("api-parity") as tmpdir:
            return by_topic(langs, tmpdir)

    grep = re.compile(args.grep) if args.grep else None
    try:
        return report(langs, show, args.check, args.suggest_renames,
                      args.include_internal, grep, args.topic,
                      args.check_ported, args.require_disposition, editions)
    except extract_rust.RegistryUnreachable as e:
        # Issue 1626 -- still a failure (a gate that cannot measure has not
        # passed), but one that says what it is. The ledger was never compared,
        # so nothing in the diff under test is implicated; re-run the job.
        sys.stderr.write(
            "[INFRA] api-parity: NO VERDICT -- the crates.io registry was "
            "unreachable, so the ledger was never compared (issue 1626).\n"
            "        Not caused by the change under test; re-run the job.\n\n"
            "%s\n" % e)
        return REGISTRY_UNREACHABLE_RC


if __name__ == "__main__":
    sys.exit(main())
