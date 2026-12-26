"""workflow-lint: the buildless checks of CI, release and runner tooling (workflows, CI
images, the pre-push hook, the provider and SDK indexes, release and runner
scripts), as one family.

GitHub #7184. Each rule is the old gate of the same name, run as a child
process with the old recipe's command (an old gate that ran several
commands is one rule per command); its nextest id is
`fast::check::workflow-lint#<rule>`, and `NROS_GATE_UNIT=<rule> just check workflow-lint`
runs one alone. The gates of this topic that stay recipes of their own are
listed, with the reason, in the pull request that made the family.
"""

from gate_family import command_rule

RULES = [
    command_rule("arm-auto-merge", "python3", "scripts/ci/arm-auto-merge.py", "--gate"),
    command_rule("bundled-interfaces-provisioned", "python3", "scripts/check/check-bundled-interfaces-provisioned.py"),
    command_rule("cancel-orphan-merge-runs", "python3", "scripts/ci/cancel-orphan-merge-runs.py", "--gate"),
    command_rule("ci-base-tools", "python3", "scripts/lib/index_tool.py", "check-extract", "config/ci-base-tools.toml", "cargo-nextest", "ninja", "make"),
    command_rule("ci-base-tools-zephyr", "python3", "scripts/lib/index_tool.py", "check-extract", "config/zephyr-ci-tools.toml", "zephyr-sdk", "zephyr-sdk-1-0-1"),
    command_rule("ci-cli-from-source", "python3", "scripts/check-ci-cli-from-source.py"),
    command_rule("ci-image-apt-packages", "python3", "scripts/check-ci-image-apt-packages.py"),
    command_rule("ci-image-inputs", "python3", "scripts/check-ci-image-inputs.py"),
    command_rule("ci-image-python-deps", "python3", "scripts/check-ci-image-python-deps.py"),
    command_rule("ci-no-fixture-tolerance", "python3", "scripts/check-ci-no-fixture-tolerance.py"),
    command_rule("dist-floors", "python3", "scripts/check-dist-floors.py"),
    command_rule("dist-or-reason", "python3", "scripts/sdk/check-dist-or-reason.py"),
    command_rule("full-gate-record", "python3", "scripts/ci/full_gate_record.py", "--gate"),
    command_rule("launch-resolve-stamp-locale", "bash", "tests/launch-resolve-stamp-locale-tests.sh"),
    command_rule("one-producer-per-tool", "python3", "scripts/check-one-producer-per-tool.py"),
    command_rule("package-xml-comments", "bash", "packages/testing/nros-tests/tests/package_xml_comment_stripping.sh"),
    command_rule("package-xml-uses", "bash", "packages/testing/nros-tests/tests/package_xml_uses_general_form.sh"),
    command_rule("peer-sweep-lanes", "bash", "scripts/check-peer-sweep-lanes.sh"),
    command_rule("pinned-tool-one-lookup", "python3", "scripts/check/check-pinned-tool-one-lookup.py"),
    command_rule("platform-provider-features", "python3", "scripts/check-platform-provider-features.py"),
    command_rule("pre-push-log", "bash", "tests/pre-push-log-tests.sh"),
    command_rule("pre-push-refs", "bash", "tests/pre-push-ref-tests.sh"),
    command_rule("prepush-hook-copy", "bash", "scripts/check/check-prepush-hook-copy.sh"),
    command_rule("prepush-tree", "bash", "scripts/check/check-prepush-tree.sh"),
    command_rule("prereq-roles", "python3", "scripts/check-prereq-roles.py"),
    command_rule("provider-announcements", "python3", "scripts/check-provider-announcements.py"),
    command_rule("queue-runner-label", "python3", "scripts/check-queue-runner-label.py"),
    command_rule("release-fixture-intermediates", "bash", "scripts/ci/release-fixture-intermediates.sh"),
    command_rule("release-manifest", "python3", "scripts/check-release-manifest.py"),
    command_rule("release-nightly", "python3", "scripts/release/nightly-select.py", "--gate"),
    command_rule("prune-nightlies", "python3", "scripts/release/prune-nightlies.py", "--self-test"),
    command_rule("release-rehearsal", "python3", "scripts/check/check-release-rehearsal.py"),
    command_rule("release-sbom", "python3", "scripts/release/gen-sbom.py", "--self-test"),
    command_rule("repo-identity", "python3", "scripts/check/check-repo-identity.py"),
    command_rule("rosdep-snapshot", "python3", "scripts/check-rosdep-snapshot.py"),
    command_rule("runner-bootstrap-src-sync", "bash", "tests/runner-bootstrap-src-sync-tests.sh"),
    command_rule("runner-context-golden", "bash", "scripts/check/check-runner-context-golden.sh"),
    command_rule("runner-host-label", "bash", "tests/runner-host-label-tests.sh"),
    command_rule("runner-sweep-hardlink", "bash", "tests/runner-sweep-hardlink-tests.sh"),
    command_rule("runner-token-argv", "python3", "scripts/check/check-runner-token-argv.py"),
    command_rule("rust-targets-covered", "python3", "scripts/check-rust-targets-covered.py", "--self-test"),
    command_rule("rust-targets-covered-tree", "python3", "scripts/check-rust-targets-covered.py"),
    command_rule("sdk-guard-can-fire", "python3", "scripts/check-sdk-guard-can-fire.py"),
    command_rule("site-config", "python3", "scripts/check-site-config.py"),
    command_rule("smoke-or-reason", "python3", "scripts/check-smoke-or-reason.py"),
    command_rule("stack-floor", "python3", "scripts/check-stack-floor.py", "--claims"),
    command_rule("submodule-provision", "bash", "tests/submodule-provision-tests.sh"),
    command_rule("sysdep-remedies", "bash", "scripts/check-sysdep-remedies.sh"),
    command_rule("vendor-fetch-pinned", "python3", "scripts/check-vendor-fetch-pinned.py"),
    command_rule("version-lockstep", "scripts/check-version-lockstep.sh"),
    command_rule("viewer-vendored-js", "python3", "scripts/check/check-viewer-vendored-js.py"),
    command_rule("workflow-build-one-paths", "python3", "scripts/check-workflow-build-one-paths.py"),
    command_rule("workflow-checkout-before-repo-path", "python3", "scripts/check-workflow-checkout-before-repo-path.py"),
    command_rule("workflow-doctor-after-setup", "python3", "scripts/check-workflow-doctor-after-setup.py"),
    command_rule("workflow-image-owner", "python3", "scripts/check/check-workflow-image-owner.py"),
    command_rule("workflow-indexed-apt", "python3", "scripts/check-workflow-indexed-apt.py"),
    command_rule("workflow-job-timeouts", "python3", "scripts/check-workflow-job-timeouts.py"),
    command_rule("workflow-matrix-expansion", "python3", "scripts/check-workflow-matrix-expansion.py"),
    command_rule("workflow-repo-env", "python3", "scripts/check-workflow-repo-env.py"),
    command_rule("workflow-runner-isolation", "python3", "scripts/check-workflow-runner-isolation.py"),
    command_rule("workflow-self-hosted-cancel", "python3", "scripts/check-workflow-self-hosted-cancel.py"),
    command_rule("workflow-sparse-imports", "python3", "scripts/check-workflow-sparse-imports.py"),
    command_rule("yaml-duplicate-keys", "python3", "scripts/check/check-yaml-duplicate-keys.py"),
]
