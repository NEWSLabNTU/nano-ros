"""fixture-lint: the fixture manifest, test-workspace and template scanners (fixture rows,
lane coverage, scaffolds, generated trees) run as one process.

GitHub #7184. Each rule is the old gate of the same name, run as a child
process with the old recipe's command (an old gate that ran several
commands is one rule per command); its nextest id is
`fast::check::fixture-lint#<rule>`, and `NROS_GATE_UNIT=<rule> just check fixture-lint`
runs one alone. The gates of this topic that stay recipes of their own are
listed, with the reason, in the pull request that made the family.
"""

from gate_family import command_rule

RULES = [
    command_rule("cmake-guard-stale-make", "./tests/cmake-guard-stale-make-tests.sh"),
    command_rule("copy-out-cmake-root", "bash", "scripts/check-copy-out-cmake-root.sh"),
    command_rule("example-build-coverage", "python3", "scripts/check-example-build-coverage.py"),
    command_rule("example-coverage-ratchet", "python3", "scripts/check-example-coverage-ratchet.py"),
    command_rule("example-leaf-build-dirs", "python3", "scripts/check-example-leaf-build-dirs.py"),
    command_rule("example-matrix", "bash", "scripts/check-example-matrix.sh"),
    command_rule("fixture-artifact-dir-inputs", "python3", "scripts/check-fixture-artifact-dir-inputs.py"),
    command_rule("fixture-build-dirs-ignored", "python3", "scripts/check-fixture-build-dirs-ignored.py"),
    command_rule("fixture-row-keep-going", "bash", "scripts/check-fixture-row-keep-going.sh"),
    command_rule("fixture-stamp-honesty", "python3", "scripts/check-fixture-stamp-honesty.py"),
    command_rule("generated-output-collisions", "python3", "scripts/check-generated-output-collisions.py"),
    command_rule("ignored-build-variant-owned", "python3", "scripts/check-ignored-build-variant-owned.py"),
    command_rule("image-launch-files", "python3", "scripts/check-image-launch-files.py"),
    command_rule("jobserver-makes-watched", "python3", "scripts/check-jobserver-makes-watched.py"),
    command_rule("leaf-row-build-class", "./tests/leaf-row-build-class-tests.sh"),
    command_rule("nextest-binary-filters", "python3", "scripts/check-nextest-binary-filters.py"),
    command_rule("nextest-no-retries", "python3", "scripts/check/check-nextest-no-retries.py"),
    command_rule("no-tracked-workspace-roots", "python3", "scripts/check-no-tracked-workspace-roots.py"),
    command_rule("offline-build-warmed", "python3", "scripts/check/check-offline-build-warmed.py"),
    command_rule("platform-rmws", "bash", "scripts/check-platform-rmws.sh"),
    command_rule("prebuilt-artifact-producers", "python3", "scripts/check-prebuilt-artifact-producers.py"),
    command_rule("staleness-probe-exemptions", "bash", "scripts/check-staleness-probe-exemptions.sh"),
    command_rule("template-scaffolds", "python3", "scripts/lib/template_scaffolds.py", "--check"),
    command_rule("scaffold-fixtures", "python3", "scripts/build/scaffold-fixtures.py", "--self-test"),
    command_rule("test-domain-assignment", "bash", "scripts/check-test-domain-assignment.sh"),
    command_rule("unignored-build-writes", "bash", "scripts/build/unignored-writes.sh", "selftest"),
    command_rule("verdict-cli-refusal", "bash", "scripts/check-verdict-cli-refusal.sh"),
    command_rule("workspace-fixture-lang-reach", "python3", "scripts/check-workspace-fixture-lang-reach.py"),
    command_rule("workspace-generated-ignored", "python3", "scripts/check-workspace-generated-ignored.py"),
]
