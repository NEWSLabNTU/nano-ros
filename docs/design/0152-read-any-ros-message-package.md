---
rfc: 0152
title: "Read any ROS 2 message package"
status: Accepted
area: build-toolchain-codegen
since: 2026-12
last-reviewed: 2026-12-11
tracked-by: ["#6331"]
amends: [0023]
supersedes: []
superseded-by: null
---

# RFC-0152 — Read any ROS 2 message package

**Status:** Accepted (the user, 2026-12-12; Q1–Q3 ruled, see "Rulings"). Tracking: #6331 and its sub-issues.

## Summary

Any interface package that `colcon build` builds, nano-ros reads, with the
same set of types and the same RIHS01 type hashes as ROS's own output.

Five decisions get there:

- **D1:** a package's interface list comes from what the package DECLARES,
  never from where its files happen to sit.
- **D2:** one ordered search list is produced in one place and handed to
  every build road.
- **D3:** the generation set is what the image depends on, transitively.
- **D4:** `.idl`-only packages are read.
- **D5 and D6:** a corpus of real ROS packages checks all of it against ROS,
  and one diagnostic explains every package nano-ros cannot read.

## Motivation / problem

RFC-0023 promised that "an unmodified ROS 2 msg package builds against
nano-ros". The roads that read a package do not keep that promise, because
each of them GUESSES where the interfaces are.

- **The guess is a folder layout.** On `main` today, every road globs
  `<pkg>/msg/`, `<pkg>/srv/` and `<pkg>/action/`:
  - cargo: `rosidl-bindgen`'s `Package::from_share_dir`, one `read_dir` per kind;
  - cmake: `NanoRosGenerateInterfaces.cmake`;
  - west: `zephyr/cmake/nros_generate_interfaces.cmake`.

  ROS does not use that rule. `rosidl_generate_interfaces(${PROJECT_NAME}
  "system/msg/Foo.msg" ...)` is a legal call, and the Autoware packages L4
  builds use it. The package builds under colcon and nano-ros found none of
  its types (#6218). #6274 replaces the guess with an any-depth walk.

- **The walk is still a guess.**
  - It would generate a `.msg` file the package does not list, which colcon
    would not.
  - Unbounded, it read the build tree: its first version made
    `nros interface list` 48 times slower, and listed two packages that do
    not exist.
  - It stays as a stopgap. This RFC says what replaces it.

- **Three roads assemble three search lists.**
  - cargo: `provider_scan::default_search_path`, `package_paths`, `NROS_PACKAGE_PATH`;
  - cmake: `_NrosFindRosMsgPackage.cmake` (`AMENT_PREFIX_PATH`, first match, then the bundled set);
  - west: `_nros_zephyr_resolve_interface`.

  Nothing checks that they agree, so the same image can resolve
  `std_msgs` from a different place on each road.

- **`.idl`-only packages are not read.** An `.idl` file is skipped as
  "auto-generated from a .msg" (`rosidl-bindgen/src/ament.rs`), which is
  wrong for a package that ships only IDL.

- **Nothing compares nano-ros with ROS on real packages.** The hash oracle
  checked a handful of types against a five-row fixture. No corpus checked a
  whole package's type list. (W6 retired both: D5's corpus replaces them.)

- **A package nano-ros cannot read fails differently on each road.** The
  three roads print different text, and some failures do not name the
  package that asked for it.

## Design

### D1 — The interface list is what the package declares

| Where the package is | Where its list comes from |
|---|---|
| Installed (an ament prefix) | the ament index resource `share/ament_index/resource_index/rosidl_interfaces/<pkg>`, which colcon writes for every interface package |
| Source (a workspace `src/`) | its own `rosidl_generate_interfaces(<target> <files>... [DEPENDENCIES ...])` call |
| Neither (no resource, no call) | the any-depth walk from #6274, with a note naming the package and saying the list was inferred |

Notes:

- **Installed packages are flat, and say so.** rosidl installs each
  interface into `share/<pkg>/<kind>/`, whatever folder its source used.
  Measured: no installed `share/<pkg>` under `/opt/ros/humble` or an Autoware
  install holds a nested `msg/` folder. The `rosidl_interfaces` resource
  lists `msg/BatteryState.msg` and `msg/BatteryState.idl` for `sensor_msgs`.
  The resource is the list; the folder is not consulted.
- **A source package's list is read the way CMake reads it.**
  - The call's arguments may be variables, `${...}` lists and
    `<absolute>:<relative>` tuples, so a regular expression over
    `CMakeLists.txt` cannot be right in general.
  - On the cmake road the list already arrives as arguments, because
    nano-ros provides `rosidl_generate_interfaces` there. A package
    generated without a list (a dependency, or a call naming no files) gets
    the CLI's list: `nros dev codegen interface-files`, the same reader the
    cargo road calls.
  - The cargo and west roads run a **recording configure**: CMake runs the
    package's own `CMakeLists.txt`, unchanged, and nothing reads it as text
    (Q1 ruling: never a static parse). Inside the recording configure only:
    - `ament_cmake` and `rosidl_default_generators` are nano-ros's stand-ins.
      The stand-in for `rosidl_generate_interfaces` writes its resolved
      arguments to a file and builds nothing.
    - Every other `find_package` resolves as it normally would when the
      package is found. When it is not found, the call succeeds without
      defining anything, so a dependency of the package's C++ code
      (`rclcpp`, a vendor library) does not stop the list being read.
    - The configure stops once the call is recorded: no generate step and no
      build, so a target the stubbed packages never defined is never needed.
  - If the package's CMake still fails to configure, that is a D6 error
    carrying CMake's own message. It is never a fallback to guessing.
  - The result is cached by the content of `CMakeLists.txt` and the files it
    names.
- **One reader.** All three roads call one reader (the `nros` CLI) and get
  the same answer. A gate refuses a new glob of `msg/`, `srv/` or `action/`
  anywhere else.
- **What changes for a package that works today: nothing.** A flat package's
  declared list and its folder contents are the same files.

### D2 — One search list, delivered to every road

- **Packages are found the way colcon finds them, at any depth.** From each
  root, the walk recurses until it meets a `package.xml` and does not descend
  below it. It skips `COLCON_IGNORE`, `AMENT_IGNORE`, hidden directories and
  `build/`, `install/` and `log/`, as colcon does, in the workspace and in
  every underlay alike (Q3 ruling).
  - Measured by ASI's workspace: today a grouped workspace
    (`src/<group>/<pkg>`) is found only when it adds
    `[workspace] package_paths = ["src/<group>"]`, because a lookup scans one
    level below each root.
  - Also measured there: a bringup package is found for the workspace
    metadata only when it sits directly under `src/<system>/`.
  - Both become the colcon rule. Every reader that looks for a package uses
    the one walker: the interface index, package discovery, the bringup and
    workspace-metadata lookup, and the provider scan. `package_paths` stays,
    for roots outside the workspace, and is never needed for depth.
- **One producer.** One function resolves the ordered list, and the first
  match wins:
  1. the source workspace;
  2. the `package_paths` its `nros.toml` names;
  3. its underlays;
  4. `AMENT_PREFIX_PATH`, in order;
  5. the interface packages nano-ros bundles.
- **Every road gets it from that producer:**
  - cargo, inside `nros configure` and `nros build`;
  - cmake, through one CLI call at configure time, registered as a
    configure dependency so a moved underlay re-runs it;
  - west, through the Zephyr module's resolver.
- **Visible.** `nros ws interface-paths` prints the list, with the reason
  each entry is on it.
- **One walker, gated.** A gate refuses a second directory walk that looks
  for `package.xml` outside the shared walker.
- **Gated, the way the build-wiring map is.** A road that resolves an
  interface package without the producer's list fails the gate, naming the
  road and the call site.

### D3 — Generate what the image depends on, transitively

- **The set is a closure.** The generation set is the transitive closure,
  over the D2 search list, of the interface packages the image's own
  packages depend on:
  - `package.xml` `<depend>`, `<build_depend>` and `<exec_depend>`;
  - then each interface package's own `DEPENDENCIES` and `package.xml`
    dependencies.
- **It replaces two things.** It no longer generates the whole workspace,
  and no longer generates a fixed list.
- **The sizing closure is the start.** `message_bound_knobs::interface_closure`
  already computes this closure for sizing; generation uses the same one.
- **An unused package is reported.** An interface package in the workspace
  that no image reaches is not generated, and configure names it.
  `configure --verbose` says why each generated one is: the code package that
  reaches it and the path.

### D4 — `.idl`-only packages

- **The front end.** The reader parses the rosidl IDL subset:
  - modules, structs, typedefs and constants;
  - bounded and unbounded strings and sequences;
  - the `@default`, `@key`, `@unit` and `@verbatim` annotations.
- **RIHS01 is computed from the parsed type**, as it is for `.msg`.
- **When the IDL is skipped.** An `.idl` that `rosidl_adapter` generated is
  still skipped where its `.msg` exists. It is recognised by its first line,
  as today.
- **Outside the subset.** A construct outside the subset is refused, naming
  the file, the line and the construct.

### D5 — A corpus of real packages, checked against ROS

- **The corpus.** Pinned interface packages, at a pinned ROS edition of
  Jazzy or later, the editions that install type descriptions (Q2 ruling;
  nothing in this check covers Humble):
  - `common_interfaces`, `rcl_interfaces`, `unique_identifier_msgs`,
    `action_msgs` and `test_interface_files`;
  - odd layouts: grouped folders as in the Autoware packages, an `.idl`-only
    package, a file listed from a nested path, and services and actions in
    group folders;
  - workspace layouts: packages grouped two levels deep
    (`src/<group>/<pkg>`) with no `package_paths`, and a bringup package
    nested below `src/<system>/<group>/`, both from ASI's workspace.
- **Two checks per package**, against what ROS produced at the same tag:
  - the type list (every msg, srv and action, by name);
  - every RIHS01 hash, against ROS's installed `share/<pkg>/<kind>/<Name>.json`.
- **Two halves:**
  - **Live**, on a schedule and on demand. It uses the edition container
    RFC-0058 already provides.
  - **Offline**, in `just ci gate`. The expected lists and hashes are
    committed per pin, so no ROS install is needed.
- **A mismatch** names the package, the type and both values.

### D6 — One error for a package nano-ros cannot read

- **One shape.** Every failure is one diagnostic with a code (RFC-0129). It
  names:
  - the package;
  - the package that wanted it;
  - the search list it used, from D2;
  - one reason:
    - not found;
    - found, but it declares no interfaces;
    - the package's own CMake failed in the recording configure, with
      CMake's message;
    - a parse error, with file, line and what was expected;
    - a construct outside the supported subset;
    - a dependency cycle.
- **A remedy line ends it**, such as "source the underlay that provides
  `<pkg>`" or "add it to `package_paths`".
- **The same on every road.** The cmake and west roads print the CLI's text.
  They do not compose their own.

## Alternatives considered

- **Keep the any-depth walk (#6274) as the rule.** It finds every layout
  seen so far, but it reads files the package does not declare. Its cost
  depends on what sits beside the package, and it can never say what the
  package meant. It stays as the fallback for a package with no declaration.
- **Parse `CMakeLists.txt` statically.** This is cheap, and right for a
  literal list. It is wrong for variables, `foreach`-built lists and
  `<abs>:<rel>` tuples, and it would have to refuse those. Rejected by the
  Q1 ruling, including as a first pass ahead of the configure.
- **Require `colcon build` first and read only the install.** That is
  always correct, but it makes a full ROS build a prerequisite of a nano-ros
  build, which is what RFC-0023 exists to avoid.
- **Generate the whole workspace.** This is simple, but an image would pay
  for packages it never uses. An unreadable package nobody depends on would
  also stop every build.

## Rulings

The user, 2026-12-12, relayed by the manager session, approved the design and
ruled the three open questions:

- **Q1: how a source package's list is read.** By running CMake, the
  recording configure, and never by static text parsing of `CMakeLists.txt`.
  The ruling left the stand-ins' reach open between (a) "stand-ins only for
  ament and rosidl, refuse the rest" and (c) "a `find_package` that never
  fails". This RFC takes **(c)**, because it is the closest to "the
  package's own CMake runs": every line of the package runs, dependencies
  that are installed resolve for real, and only a missing one is stubbed,
  inside the recording configure alone (D1).
- **Q2: the edition.** The RIHS01 hash check is Jazzy or later only.
  Nothing is built for Humble, not even a type-list-only check (D5).
- **Q3: ignore markers in underlays.** ROS convention: `COLCON_IGNORE` and
  `AMENT_IGNORE` are honoured in underlays as in the workspace (D2).

## Roadmap

| Work item | Sub-issue | Depends on |
|---|---|---|
| W1: interface list from the declaration (D1) | #6332 | |
| W2: one search list to every road (D2) | #6333 | |
| W3: dependency-driven generation set (D3) | #6206 | W2 |
| COLCON_IGNORE in the cmake scans and the search-path index (D2, Q3) | #6207 | W2 |
| W4: `.idl`-only packages (D4) | #6335 | |
| W5: one error for an unreadable package (D6) | #6336 | W2 |
| W6: the corpus, against ROS (D5) | #6337 | W1, W4 |

## Changelog

- 2026-12: drafted for the user's ruling.
- 2026-12-12: Accepted. Q1 (run CMake; the stand-ins take option (c)), Q2 (Jazzy or later only) and Q3 (markers honoured in underlays) are recorded under "Rulings", and D1, D5 and the alternatives follow them.
- 2026-12-15: W2 (#6333). D2 as built: an underlay is an entry of `NROS_INTERFACE_SEARCH_PATH`; a package configured on its own names itself and the interface packages beside it, never its parent, which a search at any depth would read to the bottom; and a link to a package is followed, a link to any other directory is not.
- 2026-12-21: W1 part 2 (#6332), W4's cmake half (#6335), W3's report (#6206). The cmake and west roads read a package's files from the CLI's one list (`nros dev codegen interface-files`), `.idl` included, and no CMake file globs an interface folder (`check-interface-file-lists`, which replaced `interface-glob-configure-depends`). A type defined by both a native file and a hand-written `.idl` is refused naming both. D3's report is `configure --verbose`, not a new `--explain` flag.
