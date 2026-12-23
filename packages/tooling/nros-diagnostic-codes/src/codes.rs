//! The diagnostic codes. This file is the single source of truth: every view
//! (`codes.lock`, the book reference, `nros explain`) is generated from it.
//!
//! A new code's number is reserved on origin with `just code-new <Name>`
//! before it is written here; reading "the next free number" is the race that
//! collided issue ids. Rows are in number order. A number is never reused or
//! renumbered: retire a code with `NNNN Retired(Name) => successor,`.
//!
//! NROS-0001 to NROS-0006 (the founding range, [`crate::FOUNDING_MAX`]) were
//! allocated in the founding commit, before claims existed; every later code
//! is claimed on origin first, and is not allocated if the claim fails.

diagnostics! {
    /// `nros configure` (and the build and run verbs that configure first)
    /// has messages to generate, `AMENT_PREFIX_PATH` is unset, and no earlier
    /// configure of the project recorded a prefix. History: RFC-0120 D2;
    /// issue 2279 (the remedy names the verb the reader ran).
    0001 AmentPrefixUnset {
        title: "ROS 2 is not sourced, and the project has messages to generate",
        surfaces: [Cli],
        remedy: "source ROS 2 in this shell (`source /opt/ros/<distro>/setup.bash`, or your \
                 overlay's `install/setup.bash`) and run the command again; later shells need \
                 not source it",
    }

    /// An image's `board` is claimed by no board descriptor's `names`.
    /// History: issue 0606 (the catalog's one resolution rule).
    0002 BoardUnknown {
        title: "an image names a board that no board descriptor claims",
        surfaces: [Cli],
        remedy: "check the spelling of the image's `board`; `nros board list` names every \
                 board this SDK has",
    }

    /// A workspace, or a project, declares no `[image.<id>]` at all.
    0003 NoImageDeclared {
        title: "the workspace declares no image",
        surfaces: [Cli],
        remedy: "add `[image.<id>] board = \"<board>\"` to the bringup package's system.toml",
    }

    /// An `[image.<id>]` table has no `board` key.
    0004 ImageNoBoard {
        title: "an image names no board",
        surfaces: [Cli],
        remedy: "add `board = \"<board>\"` to the `[image.<id>]` table in system.toml",
    }

    /// A board names a platform whose `inherits` chain reaches no built-in
    /// family (or which nothing answers to, or whose chain loops). History:
    /// issue 2310, user ruling of 2026-11-12 (option 3).
    0005 PlatformNoFamily {
        title: "a board's platform reaches no built-in family",
        surfaces: [Cli],
        remedy: "add `inherits = \"<family>\"` to the platform's nros-platform.toml",
    }

    /// `nros explain NROS-NNNN` names a code that was never allocated.
    0006 UnknownDiagCode {
        title: "no diagnostic has this code",
        surfaces: [Cli],
        remedy: "check the code against the refusal that printed it",
    }

    /// A `system.toml` env row is spelled with a knob's retired name. The
    /// knob registry (`nros-zephyr-build/knobs.toml`) holds both spellings,
    /// so the rename is mechanical and `nros fix` applies it. History:
    /// phase-484 W8 (the refusal), phase-578 W4 (its location and fix).
    0011 RetiredKnobSpelling {
        title: "a knob is spelled with its retired name",
        surfaces: [Cli],
        remedy: "rename the key to the knob's current spelling, which the refusal names; \
                 `nros fix` does it",
    }

    /// An `[image.<id>] env` (or `[image_defaults] env`) row is keyed by a
    /// knob the registry holds. A knob is stated in the image's knobs table,
    /// where its type and range are checked; the env row was deprecated in
    /// release 0.6.0 and is refused since. History: phase-484 W8 (the
    /// refusal), phase-578 W4 (its location and fix).
    0012 ImageEnvNamesKnob {
        title: "an image's env row sets a registry knob",
        surfaces: [Cli],
        remedy: "move the row to the image's `[image.<id>.knobs.<group>]` table, which the \
                 refusal names; `nros fix` does it",
    }

    /// An image's `board` is `native` or `posix`. Both were deprecated
    /// aliases of the host board, which has one name, `linux`. History:
    /// phase-500 W5 (the refusal), phase-578 W4 (its location and fix).
    0013 RetiredBoardKey {
        title: "an image names a retired host board key",
        surfaces: [Cli],
        remedy: "write `board = \"linux\"`; `nros fix` does it",
    }

    /// An image's `framework` is one its board cannot boot, or one the board
    /// decides itself. The board definition is the authority: its
    /// `frameworks` list, or the entry shape its platform implies. History:
    /// RFC-0111 (the field), phase-578 W4 (both locations).
    0014 ImageFrameworkRefused {
        title: "an image states a framework its board does not boot",
        surfaces: [Cli],
        remedy: "choose a framework from the board's `frameworks` list, or remove the line so \
                 the board's default is used",
    }

    /// The pre-build compatibility check found reasons an image cannot build
    /// for its board; each reason below it carries its own code. History:
    /// RFC-0135 D8, phase-577 W6.
    0015 ImageBoardIncompatible {
        title: "an image cannot build for its board",
        surfaces: [Cli],
        remedy: "fix each reason listed, or choose a board that has what the image needs",
    }

    /// The board and the languages of the image's packages name a
    /// combination nano-ros has no build road for (a C or C++ package on a
    /// board whose road compiles Rust only, and the like). History: RFC-0065
    /// D3; collected by RFC-0135 D8. The framework check is NROS-0014.
    0016 BoardNoBuildRoad {
        title: "no build road takes this image's languages to this board",
        surfaces: [Cli],
        remedy: "choose a board whose build road compiles every language the image uses, or \
                 move the image's C or C++ code into a package for another image",
    }

    /// The image's RMW backend needs a board capability (`[rmw.needs]`) that
    /// the board's `[board.capabilities]` does not state. History: RFC-0135
    /// D8, phase-577 W6.
    0017 RmwNeedsCapability {
        title: "the image's RMW needs a capability the board lacks",
        surfaces: [Cli],
        remedy: "choose an RMW this board can run (`nros rmw list`), or a board with the \
                 capability",
    }

    /// The image's network or link cannot be carried on this board: a link
    /// the board's `[board.net] links` does not list, an address outside its
    /// network, or an endpoint the RMW has no arm for on this platform.
    /// History: RFC-0109 D3, RFC-0103 D10; collected by RFC-0135 D8.
    0018 LinkNotOnBoard {
        title: "the image's network or link is not one the board carries",
        surfaces: [Cli],
        remedy: "change the image's `locator` or network to one the board carries (its \
                 `[board.net] links`), or choose a board that has the link",
    }

    /// A toolchain or tool the board builds with is not installed. History:
    /// RFC-0065 D2 (the toolchain preflight); collected by RFC-0135 D8.
    0019 BoardToolMissing {
        title: "a tool the board builds with is not installed",
        surfaces: [Cli],
        remedy: "run the `run:` line the reason prints; `nros setup <board>` installs \
                 everything the board needs",
    }

    /// The board package names an environment variable for its vendor SDK
    /// root (`[board.sdk] root_env`), and it is not set or names no
    /// directory. History: RFC-0135 D8, phase-577 W6.
    0020 BoardSdkRootUnset {
        title: "the board's vendor SDK root is not set",
        surfaces: [Cli],
        remedy: "export the variable the reason names, set to the vendor SDK's directory",
    }

    /// The bytes an image's sizing descriptor states it needs in RAM (task
    /// stacks, heap, transient-local retention) are more than the board's
    /// `[board.memory] ram`. A lower bound before the build; the linked
    /// image's size is the exact figure. History: RFC-0135 D8 (ruling of
    /// 2026-11-26), phase-577 W6.
    0021 ImageOverMemoryBudget {
        title: "the image needs more RAM than the board has",
        surfaces: [Cli],
        remedy: "lower what the image states (task stacks, heap, transient-local depth), or \
                 choose a board with more RAM",
    }

    /// A callback has nothing that bounds how often it is released (no rate,
    /// no `min_interarrival`, no budget), so no response-time analysis can
    /// bound it or the interference it adds. It is placed best-effort. On an
    /// image that supervises a deadline this is already a refusal; the lint is
    /// the finding everywhere else. History: RFC-0150 S1.R6, RFC-0151 D4.
    0022 RtUnboundedRelease {
        title: "a callback's releases are not bounded, so it is not analysed",
        surfaces: [Cli, BuildScript],
        remedy: "state what bounds its arrivals in the contract: `max_rate`, `arrival_curve: \
                 { min_interarrival }`, or a budget in the platform file",
        lint: ("rt-unbounded-release", Warn),
    }

    /// A callback runs once (a `Once` trigger, start-up work), so it is left
    /// out of the steady-state analysis. History: RFC-0150 S1.R9.
    0023 RtOutOfAnalysis {
        title: "a callback runs once and is left out of the steady-state analysis",
        surfaces: [Cli, BuildScript],
        remedy: "nothing, if the work belongs to start-up; give it a periodic or sporadic \
                 trigger if it recurs",
        lint: ("rt-out-of-analysis", Allow),
    }

    /// The analysis shows a deadline cannot be met: no banding of a core's
    /// ranks keeps every deadline, a callback's execution and blocking exceed
    /// its deadline, or the measured load needs more processors than the
    /// image has. History: RFC-0108 D4, RFC-0150 S7.
    0024 RtDeadlineInfeasible {
        title: "a deadline cannot be met",
        surfaces: [Cli, BuildScript],
        remedy: "the reason names the deadline and its terms; relax the deadline, lower the \
                 execution time, move work to another core, or give the image more cores",
        lint: ("rt-deadline-infeasible", Warn),
    }

    /// Two priority levels the derivation wanted were merged into one, because
    /// the image caps its levels (`max_levels`, a pin) or the kernel has too few
    /// priorities. A merged level makes its members block each other.
    /// History: RFC-0108 D4 rules 3, 5, 6 and 8.
    0025 RtLevelMerged {
        title: "two priority levels were merged into one",
        surfaces: [Cli, BuildScript],
        remedy: "raise `max_levels`, unpin the sched task the reason names, or choose a \
                 kernel configuration with more priorities",
        lint: ("rt-level-merge", Warn),
    }

    /// The board or port cannot realize what the derivation asked for: a
    /// priority above the transport, a budget, a deadline order, a core
    /// placement or a task binding, so it is realized in a weaker form or not
    /// at all. History: RFC-0150 S6, RFC-0079.
    0026 RtNotRealized {
        title: "the board cannot realize a scheduling parameter as asked",
        surfaces: [Cli, BuildScript],
        remedy: "the reason names the parameter and what was done instead; choose a board or \
                 kernel configuration that provides it, or accept the weaker form",
        lint: ("rt-realization", Warn),
    }

    /// A response-time bound rests on a fact nobody stated: the kernel's
    /// overheads, the RMW backend's own work, its locks, an
    /// interrupt source, a queue's depth, or whether an arrival waits one more
    /// pass. The bound is computed without it, so it is not a proof.
    /// History: RFC-0150 S7, RFC-0151 D4 and D13.
    0027 RtPremiseUnstated {
        title: "a response-time bound rests on a fact nobody stated",
        surfaces: [Cli, BuildScript],
        remedy: "state the fact the reason names: in the board's timing profile, the RMW's \
                 descriptor, or the contract",
        lint: ("rt-premise", Warn),
    }

    /// A response-time bound uses an execution time that is stated by hand:
    /// not measured on the target with a margin, and not bounded by a
    /// probabilistic or static analysis tool. The bound is only as strong as
    /// its weakest execution time. History: RFC-0150 §6.7, RFC-0151 D20.
    0029 RtEvidenceWeak {
        title: "a response-time bound uses an execution time stated by hand",
        surfaces: [Cli, BuildScript],
        remedy: "bound the execution time the reason names in the board's WCET profile: \
                 measure it on the target with a stated margin, or name the tool that \
                 bounded it (`bound_method`)",
        lint: ("rt-evidence", Warn),
    }

    // #6310, RFC-0151 D8: the sensitivity pass at L4.
    /// A callback meets its deadline, but an execution time behind the
    /// bound can grow by less than a fifth before some callback is not shown
    /// to meet its deadline. An
    /// execution time stated by hand is routinely wrong by more than that.
    0030 RtHeadroomTight {
        title: "a deadline is met with little room for error in an execution time",
        surfaces: [Cli, BuildScript],
        remedy: "bound the execution time the reason names (measure it on the target or \
                 name the tool that bounded it), shorten it, or give a longer \
                 deadline or a more urgent level to the callback first not shown to meet its \
                 deadline",
        lint: ("rt-headroom", Warn),
    }

    // #6327, RFC-0151 D2: each level's validator.
    /// The real-time compiler built a level of its schedule whose facts
    /// contradict each other: a callback recorded twice, a zero execution
    /// time, a level whose threshold is not its most urgent member's rank, a
    /// node in two levels. The system was not wrong; the compiler was. It is
    /// checked in debug builds and tests always, and in a release build when
    /// asked for.
    0031 RtLevelInvalid {
        title: "the real-time compiler built an inconsistent schedule level (a compiler bug)",
        surfaces: [Cli, BuildScript],
        remedy: "report it to nano-ros with the image's `system.toml`, its launch file and \
                 contracts, and the full message; the fact it names is the one the compiler \
                 got wrong",
    }

    // #6311, RFC-0150 S8.R5r: the realized FTTI pass at L4.
    /// A hazard's fault-tolerant time interval is not kept by the latencies
    /// the image realizes: with every term bounded, detection plus reaction
    /// exceeds the interval (or a level's own deadline). Or the interval is
    /// not shown at all, because a verdict the check needs has no bound.
    0032 RtFttiRealized {
        title: "a hazard's fault-tolerant time interval is not kept, or not shown, on this image",
        surfaces: [Cli, BuildScript],
        remedy: "the reason names the level, its deadline and each realized term; shorten the \
                 slowest term (the monitor's window, the reaction's period or response time), \
                 or bound the verdict it names",
        lint: ("rt-ftti", Warn),
    }

    // #6648, RFC-0154 D3 M3: the merge-semantics pass at L2.
    /// A path triggered by two or more inputs with no `sync:` is released
    /// once per message on each, at the sum of their rates, not once per
    /// pair. A note: the sum is correct ROS behaviour.
    0033 RtMergeRateSum {
        title: "a path is released at the sum of its inputs' rates",
        surfaces: [Cli, BuildScript],
        remedy: "nothing, if the path handles each input on its own; state `sync:` on the \
                 path to release it once per matched set",
        lint: ("rt-merge-rate-sum", Allow),
    }

    // #6648, RFC-0154 D3 M3.
    /// As `RtMergeRateSum`, and a contract downstream states a lower rate
    /// for what the path publishes: the sum is an error of intent.
    0034 RtMergeRateMismatch {
        title: "a path is released at the sum of its inputs' rates, above what its readers state",
        surfaces: [Cli, BuildScript],
        remedy: "state `sync:` on the path to release it once per matched set, or raise the rate \
                 its readers state",
        lint: ("rt-merge-rate-mismatch", Warn),
    }

    // #6648, RFC-0154 D3 M4.
    /// A synchronised path cannot be shown to find a matched set for every
    /// message of its slowest input: an `exact` policy with no common stamp
    /// source, or an `approximate` window below the bound its inputs'
    /// periods and jitters need. Its matched rate then has no lower bound.
    0035 RtMergeUnmatched {
        title: "a synchronised path's matched rate has no lower bound",
        surfaces: [Cli, BuildScript],
        remedy: "the reason names each missing fact; widen `sync.max_interval` to the bound it \
                 names, or make the inputs' stamps share a source",
        lint: ("rt-merge-unmatched", Warn),
    }

    // #6648, RFC-0154 D3 M5.
    /// A `timeout_any` path publishes when its timeout expires, so an output
    /// may lack an input: the age of that input is not bounded by the
    /// output. A note.
    0036 RtMergeMayBeAbsent {
        title: "a `timeout_any` path's output may lack an input",
        surfaces: [Cli, BuildScript],
        remedy: "nothing, if a partial set is acceptable; use `approximate` if every output \
                 needs every input",
        lint: ("rt-merge-may-be-absent", Allow),
    }

    // #6650, RFC-0154 D1 and D5: the chain-compose pass.
    /// An event chain's input route has no bound: a term of one of its
    /// segments is missing. The reason lists every missing fact, with the
    /// endpoint and the key to state, and every term not bounded for another
    /// reason.
    0037 RtChainUnbounded {
        title: "an event chain's route has no end-to-end bound",
        surfaces: [Cli, BuildScript],
        remedy: "state each fact the reason lists as missing, on the endpoint it names; a term \
                 named as not analysed has no key to state",
        lint: ("rt-chain-unbounded", Warn),
    }

    // #6650, RFC-0154 D1.
    /// An event chain's input route holds a construct the composition has no
    /// sound rule for, such as a source that runs once.
    0038 RtChainUnanalysable {
        title: "an event chain's route holds a construct the analysis cannot bound",
        surfaces: [Cli, BuildScript],
        remedy: "the reason names the construct and the rule that refuses it; start the chain \
                 from a source the steady-state analysis covers",
        lint: ("rt-chain-unanalysable", Warn),
    }

    // #6650, RFC-0154 D1 and D5 step 4.
    /// An event chain's input route is bounded, and its bound exceeds the
    /// chain's `max_latency`. One bound answers both reaction time and data
    /// age.
    0039 RtChainMisses {
        title: "an event chain's end-to-end bound exceeds its `max_latency`",
        surfaces: [Cli, BuildScript],
        remedy: "the reason gives each segment's terms; shorten the largest (a reader's period, \
                 a synchroniser's window, a response time), or relax `max_latency`",
        lint: ("rt-chain-misses", Warn),
    }

    // #6819, RFC-0151 Q8 as amended 2026-12-16.
    /// Nothing checks that no timer or guard condition is created after the
    /// first spin, so a safety image's timing evidence assumes it.
    0043 RtLateCreation {
        title: "nothing checks that no timer or guard condition is created after the first spin",
        surfaces: [Cli, BuildScript],
        remedy: "create every timer and guard condition before the first spin; the report lists \
                 this as an unchecked assumption, for a reviewer to confirm in the code",
        lint: ("rt-late-creation", Warn),
    }

    /// A ROS interface package an image needs cannot be read: it is not on
    /// the search list, declares no interfaces, its own CMake failed in the
    /// recording configure, an interface file does not parse or uses a
    /// construct outside the supported subset, or its dependencies form a
    /// cycle. One text on every road. History: RFC-0152 D6, GitHub #6336.
    0044 InterfacePackageUnreadable {
        title: "an interface package the image needs cannot be read",
        surfaces: [Cli, Cmake],
        remedy: "the reason names what to change: for a package that is not found, source the \
                 underlay that provides it or add its directory to `[workspace] package_paths` \
                 in nros.toml; `nros ws interface-paths` prints the list that was searched",
    }

    // GitHub #6767, RFC-0151 D18.
    /// A board states that its RMW defers a write the socket cannot take, and
    /// how soon the link drains the buffer. That drain time is a claim about
    /// the network, which no measurement on the node can back, so a bound
    /// resting on it rests on a stated assumption.
    0046 RtLinkAssumption {
        title: "a bound rests on a stated assumption about how soon the link drains",
        surfaces: [Cli, BuildScript],
        remedy: "confirm the board's `deferral_us` against the network the image runs on; the \
                 report lists it as an assumption. A safety image accepts it explicitly with \
                 `[lints] rt-link-assumption = \"warn\"`",
        lint: ("rt-link-assumption", Warn),
    }

    // GitHub #6326, RFC-0151 D4: a safety refusal, coded.
    /// An image that supervises a deadline has a callback whose arrivals
    /// nothing bounds, so no response time can be stated for it and the
    /// guarantee the contract asks for cannot be backed. It is a refusal, not
    /// a lint: no `[lints]` row lowers it. On an image that supervises
    /// nothing, the same callback is the `rt-unbounded-release` lint.
    /// History: RFC-0150 S1/S2, GitHub #6812.
    0047 RtSafetyUnbounded {
        title: "an image that supervises a deadline has a callback whose arrivals nothing bounds",
        surfaces: [Cli, BuildScript],
        remedy: "state what bounds the callback's arrivals, as the reason names: `max_rate` or \
                 `arrival_curve: { min_interarrival }` in its contract, or a budget in the \
                 platform file",
    }

    // GitHub #6326, RFC-0151 D4: a safety refusal, coded.
    /// On an image that supervises a deadline, a level's urgency, deadline or
    /// budget is not realized by the port as the analysis asked, on a core
    /// that runs a protected callback, so the bound that callback's guarantee
    /// rests on does not hold. A refusal, not a lint. On an image that
    /// supervises nothing it is the `rt-realization` lint.
    /// History: RFC-0150 S6.R8.
    0048 RtSafetyUnrealized {
        title: "a level a protected callback depends on is not realized as the analysis asked",
        surfaces: [Cli, BuildScript],
        remedy: "the reason names the level, the dimension and what the port did instead; \
                 choose a board or kernel configuration that realizes it, or move the \
                 protected callbacks to a core that does",
    }

    // GitHub #6326, RFC-0151 D4: the contract-level agreement checks, coded.
    /// The contract states an endpoint's QoS and a `qos_overrides.*`
    /// parameter states it too, and they disagree, or the parameter cannot
    /// be read. They are two statements about one fact, so the build cannot
    /// pick one. History: RFC-0100 D8, issue 1190.
    0049 ContractQosDisagreement {
        title: "the contract and a `qos_overrides` parameter disagree about an endpoint's QoS",
        surfaces: [Cli, BuildScript],
        remedy: "make the two agree: change the contract's QoS or the `qos_overrides.*` \
                 parameter the message names, or delete the parameter so the contract alone \
                 states it",
    }

    // GitHub #6326, RFC-0151 D4: the contract-level agreement checks, coded.
    /// A hazard's fault-tolerant time interval is provably overrun by the
    /// latencies the contract declares (detection by its monitors plus the
    /// reaction path), or the hazard names a reaction, mode or level the
    /// model does not have, so it cannot be checked. History: RFC-0150 S8,
    /// phase-462 W3a.
    0050 ContractFttiOverrun {
        title: "a hazard's FTTI is overrun by the declared latencies, or cannot be checked",
        surfaces: [Cli, BuildScript],
        remedy: "the message names the hazard and each term: shorten the monitor window or \
                 the reaction path's latency, lengthen the interval if the hazard allows it, \
                 or fix the reaction, mode or level the hazard names",
    }

    // GitHub #6326, RFC-0151 D4: the contract-level agreement checks, coded.
    /// The contract's `on_violation` reaction and the sched task table's
    /// `deadline_policy` disagree, two nodes on one sched task ask for
    /// different reactions, or the reaction names no node path. One sched
    /// task has one reaction, so the build cannot honour both. Or the
    /// reaction path is one the violation never starts, or its hop is over
    /// the subscriber's `within` (rlm K34). History: phase-462 W2, #7291.
    0051 ContractFaultReactionDisagreement {
        title: "a contract's fault reaction cannot be baked as stated",
        surfaces: [Cli, BuildScript],
        remedy: "make the contract's `on_violation` and the sched task's `deadline_policy` \
                 agree, give nodes that need different reactions their own sched tasks, or \
                 name a node path that exists",
    }

    // GitHub #7058.
    /// The contract states timing (a latency, a supervised deadline, a chain
    /// or a hazard) and the build analysed no response time, because no node
    /// declares a callback group. A warning; on a safety image (one with a
    /// `supervise:` path) the safety profile stops the build (user ruling
    /// 2026-12-22, GitHub #7058).
    0052 RtNotAnalysed {
        title: "the contract states timing and no response time was analysed",
        surfaces: [Cli, BuildScript],
        remedy: "declare callback groups, so the build can rank the callbacks and check their \
                 response times; or accept it with `[lints] rt-not-analysed = \"allow\"`",
        lint: ("rt-not-analysed", Warn),
    }

    // GitHub #7445.
    /// The contract declares a hazard at an ASIL and supervises no node path,
    /// so no run-time deadline enforcement backs it: a missed deadline is
    /// caught only by the fault reactions the contract names, if at all. User
    /// ruling 2026-12-22.
    0057 RtHazardUnsupervised {
        title: "an ASIL hazard is declared and no run-time deadline enforcement backs it",
        surfaces: [Cli, BuildScript],
        remedy: "supervise the node paths the hazard depends on (`supervise:` with a route \
                 deadline, a reaction and a mechanism), or accept it for the image with \
                 `[lints] rt-hazard-unsupervised = \"allow\"` and show by other means how a \
                 missed deadline is caught",
        lint: ("rt-hazard-unsupervised", Warn),
    }

    // GitHub #6326, RFC-0108 D8.3: the blocking-call rule, coded (M1).
    /// A service or action client states `call: blocking` and its server
    /// runs on the client's own level, which deadlocks, or on one that cannot
    /// preempt it, a priority inversion bounded by all the work between. No
    /// table lowers it: the call cannot be answered in time on any image.
    0058 RtCallUnanswerable {
        title: "a blocking call waits for a server that cannot run before it",
        surfaces: [Cli, BuildScript],
        remedy: "make the call `call: async` (send now, take the response on a later \
                 release), or run the server at a level that preempts the client's",
    }

    // GitHub #7091, #6326: an async client's missing timeout, as a lint
    // (nros 142's ruling on #6326).
    /// A service client states `call: async` and no `timeout`: a request
    /// nobody answers stays open until the RMW backend gives it up, and
    /// nothing bounds when the component learns it. A warning; the safety
    /// profile denies it.
    0059 RtCallUnbounded {
        title: "an async service client states no timeout",
        surfaces: [Cli, BuildScript],
        remedy: "state `cli.<endpoint>.timeout` on the client in the contract, or accept it \
                 for the image with `[lints] rt-call-unbounded = \"warn\"` and handle a \
                 missing reply in code",
        lint: ("rt-call-unbounded", Warn),
    }

    // GitHub #6326, RFC-0108 D8.3.
    /// A client of a server that cannot preempt it states no `call:`, or one
    /// side of a call runs on no level of the image, so the blocking-call
    /// rule cannot judge the call.
    0060 RtCallUnjudged {
        title: "a call the blocking-call rule cannot judge",
        surfaces: [Cli, BuildScript],
        remedy: "state `call: async` or `call: blocking` on the client in the contract, and \
                 place both nodes' callback groups on the image's sched tasks",
        lint: ("rt-call-unjudged", Warn),
    }

    // GitHub #6327 (RFC-0151 D15): the analysable profile's restrictions, one
    // lint each, in the group `nros::analysable` (`GROUPS`). A safety image
    // denies the group (Q8); other images warn.
    /// The analysable profile's restriction "every interrupt source stated"
    /// (#6301) is broken: the board's timing profile states no interrupt
    /// sources, so their interference is not in any response-time bound.
    0061 RtProfileInterrupts {
        title: "an interrupt source is not stated, so interference is incomplete",
        surfaces: [Cli, BuildScript],
        remedy: "state the board's interrupt sources in the timing profile the image selects, \
                 one `[[timing.profiles.<name>.interrupts]]` row each, or `interrupts = []` for \
                 a board with none",
        lint: ("rt-profile-interrupts", Warn),
    }

    /// The analysable profile's restriction "no blocking call inside a
    /// callback unless it is a declared suspension" (#6302) is not shown: a
    /// path states no `suspension`, or the work at the end of a pass waits in a
    /// way the analysis refuses, so a wait mid-callback is not in the bound.
    0062 RtProfileSuspension {
        title: "a callback may wait mid-run and no suspension is declared",
        surfaces: [Cli, BuildScript],
        remedy: "state `suspension` beside each path's execution-time bound (`none`, or the \
                 wait it makes), and make a call that waits an asynchronous one",
        lint: ("rt-profile-suspension", Warn),
    }

    /// The analysable profile's restriction "no resource with protocol
    /// `None`" (D13) is broken: a lock taken at its level and at a less urgent
    /// one states no protocol, so the blocking it causes has no bound.
    0063 RtProfileLockProtocol {
        title: "a shared lock states no protocol, so its blocking has no bound",
        surfaces: [Cli, BuildScript],
        remedy: "state the lock's protocol (`inheritance` or `ceiling`) and its longest hold in \
                 the RMW's descriptor, or run the RMW executor-polled so the lock is not shared \
                 across priorities",
        lint: ("rt-profile-lock-protocol", Warn),
    }

    /// The analysable profile's restriction "the executor lock held per
    /// callback, never per pass" (P-lock) is not shown: how the executor holds
    /// its lock across the work at the end of a pass is not stated, or the image
    /// is built for measurement and holds it whole, so the pass tail has no
    /// bound.
    0064 RtProfilePassLock {
        title: "the executor's lock may be held for a whole pass",
        surfaces: [Cli, BuildScript],
        remedy: "run the image's work on one level per core, or build it without \
                 `executor.measure_whole_tail`; until the executor states how it holds its lock \
                 across a pass tail, accept it for the image",
        lint: ("rt-profile-pass-lock", Warn),
    }

    // GitHub #6307 (manager ruling 2026-12-23): the host board's core count
    // is its machine's.
    /// An image on the host board, whose machine decides how many cores
    /// there are and what else runs on them: each core is analysed alone and
    /// no response bound on the image is a guarantee. A note no safety
    /// profile denies; a host build is not a real-time target.
    0065 RtCoresHostDecided {
        title: "the host decides the image's cores, so no response bound is a guarantee",
        surfaces: [Cli, BuildScript],
        remedy: "run the image on a board that states its cores for a bound that holds, or \
                 accept the note with `[lints] rt-cores-host = \"allow\"`",
        lint: ("rt-cores-host", Warn),
    }

    // GitHub #6329 (RFC-0151 M5): `nros rt compare`.
    /// A run observed a response time, an execution time or a missed
    /// deadline beyond what the analysis bounded, so the bound was not one:
    /// a fact it rests on is wrong.
    0066 RtObservedAboveBound {
        title: "a run observed more than the analysis bounded",
        surfaces: [Cli],
        remedy: "find the fact the bound rests on that the run broke: an execution time stated \
                 too small, an interrupt or a load the image's timing profile does not state, or \
                 a release faster than the contract says; correct it and rebuild",
    }

    // GitHub #7556 follow-up (manager ruling 2026-12-23): a plain
    // subscription on a protected topic.
    /// A subscription on a topic the image receives as E2E companion frames
    /// uses the plain form. It is handed verified payloads only: a refused
    /// frame is skipped and logged, and the callback is never told one was
    /// refused. A warning; the safety profile denies it, and a subscriber that
    /// states `e2e: required` makes it an error on every image. The build
    /// bakes the level into the image's companion table and the registration
    /// applies it, so a denied one fails when the image boots.
    0067 E2ePlainSubscription {
        title: "a subscription on an E2E-protected topic is not told about refused frames",
        surfaces: [Cli, BuildScript, Runtime],
        remedy: "subscribe with the safety form (`_with_safety`, or `_validated` in C), whose \
                 callback is handed each refusal, or accept the plain form for the image with \
                 `[lints] e2e-plain-subscription = \"warn\"`",
        lint: ("e2e-plain-subscription", Warn),
    }

    // GitHub #7291 (rlm owner's ruling on #7295): a fault reaction whose hop
    // the build cannot bound is a premise gap of the analysable profile.
    /// The analysable profile's restriction "every fault reaction's hop is
    /// bounded" is not shown: a term of the hop is not stated (a timer's
    /// release jitter, a path's `max_latency`, or the wait of a path that
    /// `reads:` the input), so the hop's floor fits `within` and nothing
    /// shows the hop does.
    0068 RtProfileReaction {
        title: "a fault reaction's hop is not bounded, so `within` is not shown",
        surfaces: [Cli, BuildScript],
        remedy: "state the missing term: the timer's release jitter in the target's platform \
                 file, the path's `max_latency`, or a `max_outage` on the input that triggers a \
                 reading path",
        lint: ("rt-profile-reaction", Warn),
    }

    // GitHub #7061 (the user's ruling of 2026-12-18): the analysable profile
    // stops on the single-executor fallback.
    /// The analysable profile's restriction "each sched task runs on its own
    /// executor" is broken: a node binds its callback groups to more than one
    /// sched task, and a per-task executor builds whole nodes, so the image
    /// runs every task on ONE executor as priority contexts. No task preempts
    /// another, so the per-task priorities the analysis assumes are not the
    /// ones the image runs.
    0069 RtProfileSplitNode {
        title: "a node's callback groups span sched tasks, so its tasks run on one executor",
        surfaces: [Cli, BuildScript],
        remedy: "give each group its own node, or bind all of a node's groups to one sched \
                 task, so each task gets its own executor thread",
        lint: ("rt-profile-split-node", Warn),
    }
}
