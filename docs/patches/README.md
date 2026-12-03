# Patches kept for an issue

Each file here is a `git format-patch` that an issue refers to. The patch is
named after its issue (`NNNN-<slug>.patch`), and the issue links it by path.

A patch lives here, not beside its issue, because issues move to GitHub and
their Markdown files are retired. A patch outside `docs/issues/` keeps a stable
path, and the migrated issue links it pinned to a commit.

When a patch's commit lands where it belongs (a fork's patch branch, say),
link that commit from the issue and delete the file here.

| Patch | Issue | Status |
| --- | --- | --- |
| `0917-lan9118-rx-fifo.patch` | 0917 (archived) | Diagnosis aid only. Not to be shipped. |
| `1822-multicast-join-advertises-resolution.patch` | 1822 | Waits for the maintainer to push it to the zenoh fork. |
