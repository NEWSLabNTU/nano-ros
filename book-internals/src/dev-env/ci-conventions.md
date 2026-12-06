# CI conventions for nano-ros

A new GitHub Actions workflow should work on its **first** push. The Phase 196
bring-up of `zephyr-dual-line.yml` cost seven stacked CI rounds because each
workflow re-discovered the same fresh-runner gaps (no submodules, no ROS, no
Python 3.12, wrong runner OS). This page is the checklist + copy-paste snippets
that close that gap class. Pair it with the live workflows in
`.github/workflows/` — they are the worked examples.

> **Some workflow names on this page are HISTORICAL.** The fresh-runner
> discipline below is current and still load-bearing; the files it was learned
> from were consolidated by the phase-253 CI reorg and again by phase-395. Every
> such name is listed in the "Historical workflow names" table at the foot of
> this page, with what replaced it. A name NOT in that table must name a file
> that exists — `check-ci-doc-workflow-refs` enforces exactly that, because a
> doc citing a workflow nobody can open sends a reader looking for a file rather
> than for the rule it was illustrating.

## The mental model: the runner is a fresh clone, nothing else

A GitHub runner has the repo at the recorded commit and the runner image's
default tools. It has **no** submodules, **no** ROS, **no** SDKs, and an OS-pinned
Python. Every assumption your laptop satisfies silently is a CI failure. Walk the
job as if you just cloned into an empty container.

## Conventions

### 1. Init only the submodules you need — never recursive-all

`actions/checkout@v4` initializes **no** submodules. Init the specific paths the
job touches; never `submodules: recursive` on checkout (the platform/RTOS
submodules are large and fork-pinned — a full recursive init is slow and pulls
trees the job will never read).

```yaml
- uses: actions/checkout@v4
- name: Init needed submodules
  run: git submodule update --init --recursive packages/codegen
  # add others a job actually builds, e.g.:
  #   third-party/dds/cyclonedds packages/rmw/zenoh/zpico-sys/zenoh-pico
```

**The rule — build the in-tree `nros`, then provision via it; never hand
`git submodule update`.** A *user* builds the `nros` CLI from source
(`scripts/bootstrap.sh` — nano-ros is a source distribution, phase-288
D1/D2) and runs `nros setup` to provision sources from
`nros-sdk-index.toml` — they don't `git submodule update` their libc /
zenoh-pico / cyclonedds fork. CI simulates exactly that. There is **no**
hand-init step:

```yaml
- name: Build the nros CLI (source, per-checkout)
  run: |
    git submodule update --init packages/cli/third-party/play_launch
    cargo build --release --manifest-path packages/cli/Cargo.toml --bin nros
    echo "$PWD/packages/cli/target/release" >> "$GITHUB_PATH"
# board's whole toolchain + source set:
- run: nros setup <board> --rmw <rmw>
# or a specific source (submodule) by name:
- run: nros setup --source <name> [--source <name>…]
```

The build's own interface codegen resolves this same per-checkout `nros`
(via `$NROS_CLI` / PATH / `scripts/build/cargo.sh::nros_cli_bin`) as its
codegen tool. Caching the built binary is safe (see the source-cache
caveat below); caching `nros setup --source` dirs is NOT (phase-253).

If a build needs a source the index doesn't provision, **that is an index/`nros`
bug to fix** (add the `[source.*]` entry / teach `nros`), never a `git submodule`
line in the workflow. Examples: `dep-chain.yml` (per-board), `ci.yml` (px4-rs via
`--source`), `zephyr-dual-line.yml` (zenoh-pico + cyclonedds-src + px4-rs via
`--source`).

### 2. ROS 2 for the interface codegen

`nros dev codegen rust` / `nros dev codegen` resolve a message package's `msg/*.msg`
via `AMENT_PREFIX_PATH` from a sourced ROS 2. Provide it and `source` before any
build that codegens interfaces:

```yaml
- name: Install ROS 2 Humble
  uses: ros-tooling/setup-ros@v0.7
  with:
    required-ros-distributions: humble
# ... then in the build step:
- run: source /opt/ros/humble/setup.bash && <build command>
```

### 3. Runner OS follows the ROS distro

`ros-tooling/setup-ros` keys off the runner OS. Humble's baseline is **jammy**, so
any job that sources ROS 2 Humble must `runs-on: ubuntu-22.04` (not the floating
`ubuntu-latest`, which has moved to noble). Pure-lint jobs that need no ROS can
stay on `ubuntu-latest`.

### 4. Python 3.12 via `uv` for the Zephyr line

Zephyr 4.4 needs Python ≥3.12; `scripts/zephyr/provision-py312-venv.sh` requires
`uv` with no fallback. Add it before the Zephyr setup:

```yaml
- uses: astral-sh/setup-uv@v5
```

### 5. Build the in-tree `nros` CLI — there is no released binary

nano-ros is a source distribution (phase-288 D1/D2): the CLI is built
per-checkout from `packages/cli/` (one checkout = one CLI = one runtime
ABI). Every lane that needs `nros` runs the same
`cargo build --release --manifest-path packages/cli/Cargo.toml --bin nros`
(see §1). The pre-288 prebuilt route (`NEWSLabNTU/nros-cli` Releases +
`install.sh`, Phase 195) is retired.

### 6. Canonical codegen invocation: `nros dev codegen --args-file`

The low-level codegen entrypoint is the `codegen` subcommand
(`nros dev codegen --args-file …`); the old top-level `nros --args-file …` was
removed in Phase 195. Build glue (`*.cmake`, `*.just`, `*.sh`) that drops the
subcommand silently breaks interface generation. The
`codegen-convention.yml` lint (`scripts/ci/codegen-invocation-check.sh`) enforces
this — don't reintroduce the bare form.

### 7. Concurrency: cancel-in-progress per ref

Push-storms (a maintainer landing several commits) otherwise queue redundant
runs. Cancel the in-flight run for the same ref:

```yaml
concurrency:
  group: <workflow-name>-${{ github.ref }}
  cancel-in-progress: true
```

Note the side effect: rapid pushes show **cancelled** runs for the superseded
commits — that is the dedup working, not a failure. Judge a commit by the run on
*its own* SHA.

### 8. Path-filter triggers to what the workflow proves

Scope `on.push`/`on.pull_request` `paths:` to the inputs the job actually
validates, plus the workflow file itself. Keeps the matrix off unrelated commits.
Always include `workflow_dispatch:` so a workflow can be re-run by hand.

## How `just ci quick` picks the tier

The rule is [GL-0159](../../../docs/guidelines/0159-the-diff-picks-the-tier.md);
this is how the two scripts apply it.

`scripts/ci/gate-tier.py` decides what counts as docs: anything under
`book/` or `book-internals/`, and any `*.md`, except a file Rust source reads
(`include_str!` or a repo-path literal). Non-Markdown files under `docs/`, an
empty diff and a diff the script cannot compute take the full gate.

`scripts/ci/quick-scope.py` decides the quick tier: every non-doc path sits
inside a package of the root, `packages/cli` or `packages/runners` workspace,
and none is a workspace-wide input (a root `Cargo.toml`, a `Cargo.lock`,
`rust-toolchain*`, `.cargo/`, `.config/nextest.toml`) or a submodule pin. It
runs `check fast`, `cargo clippy -p <changed> --all-targets` and
`cargo nextest run -E 'rdeps(=<changed>)'` per workspace. A change to a root
crate the CLI compiles (`packages/cli/cli-source-dirs.txt`) also runs the CLI
workspace's whole unit suite.

`rdeps(=<pkg>)` is the package plus everything that depends on it, so a leaf
crate runs its own tests and a core crate runs every member that reaches it.
`just ci l1` is the old name of `just ci gate` and still forwards.

## Cost discipline

- **Validate the dep chain, don't rebuild the world.** Full per-platform builds
  are expensive; `dep-chain.yml` proves every `(board, rmw)` cell *resolves*
  (`nros setup` + codegen + `cargo tree`, no compile) in one cheap job. Reserve
  full builds for the sparse lanes (`zephyr-dual-line`, `just build-all`).
- **Cache the heavy SDKs.** A job that re-installs the ~1 GB Zephyr SDK and
  west-updates from scratch every run should cache `scripts/zephyr/sdk` + the
  workspace (Phase 196.3 follow-up).

## Preconditions must fail loud

Mirroring the repo-wide test rule (`CLAUDE.md`): a CI step whose precondition is
unmet must **exit non-zero**, never warn-and-pass. `scripts/ci/*` check
`AMENT_PREFIX_PATH`, the `nros` binary, etc. up front and `exit 1` with a fix
hint. A green check must mean the thing was actually validated.

## Split CI into a core lane + per-platform lanes

CI is split so each workflow provisions only what it validates — keeping
per-workflow minutes low and failures isolated to one platform:

- **Core-libraries lane** (`ci.yml`, job `core-libs`) — the portable `no_std`
  core crates cross-checked on bare embedded targets. No SDKs, no submodules; the
  only setup is a `rustup target add`. Split by target (one job per target,
  parallel), each a single `cargo check` over the crates compatible with it
  (e.g. `nros-rmw-cffi` needs atomic CAS, so it's checked on `thumbv7m` but not
  `riscv32imc`).
- **Cross-platform resolution lane** (`dep-chain.yml`) — proves every
  `(board, rmw)` dep chain *resolves* via one cheap job (`nros setup` per board
  pulls only that board's tools; ROS installed once). No compiles.
- **Per-platform build lanes** — one workflow per platform, each pulling only
  that platform's SDK + submodules (`zephyr-dual-line.yml` is the template). The
  heavy lanes; add a new one per platform rather than fattening a shared job.

## The worked examples

| Workflow | What it shows |
|----------|---------------|
| `gate.yml` | the fast gate: path-filtered jobs, container image + credentials, build-CLI-from-source, `nros setup --source` provisioning |
| `host-tests.yml` | ROS on the runner, and installing a package rather than assuming it |
| `nightly.yml` | the broad matrix, and lanes too expensive to gate a merge |
| `queue.yml` | `merge_group`, `cancel-in-progress: false`, and a self-hosted job interlocked on a repo variable |
| `post-submit.yml` | push-to-`main` scope, and why `cancel-in-progress` is right here and wrong in the queue |
| `publish.yml` | a cheap lane with no toolchain at all |

### Historical workflow names

These files no longer exist. They are named above and in the prose because the
lessons were learned from them; do not go looking for them.

| Historical | Replaced by |
|------------|-------------|
| `ci.yml` | `gate.yml` (fast gate) + `nightly.yml` (matrix) — phase-253 |
| `dep-chain.yml` | `nightly.yml`; the check itself is `scripts/ci/dep-chain-check.sh` |
| `zephyr-dual-line.yml` | `nightly.yml` |
| `codegen-convention.yml` | `gate.yml`; the lint is `scripts/ci/codegen-invocation-check.sh` |
| `sdk-index-gate.yml` | `gate.yml`, job `sdk-index` |
| `host-integration-tests.yml` | `host-tests.yml` |
| `build-wide.yml` | `queue.yml`'s self-hosted L3 job (`just ci matrix build` per merge group) — deleted 2026-10-03, dispatch-only since phase-413 W1 |
