"""The `fixtures-manifest.py west-leaves` record layout, in ONE place.

Every reader of a west-leaves record takes its columns from here (Python
readers import it; `zephyr-fixture-leaves.sh` and `nros_tests::fixtures::lane`
compare their own column lists with `fixtures-manifest.py west-leaf-fields`,
which prints this tuple), so a new column is added here and every reader that
disagrees fails loudly instead of silently reading the column before it.

Append only: the shell reader's last `read` variable takes the remainder of
the line, so a column inserted mid-record would shift every one after it.
"""

FIELDS = (
    "board",           # the west `-b` board
    "lang",
    "lang_tag",
    "rmw",             # the rmw LABEL (`default` for an rmw-less row)
    "role",
    "dir",             # the application dir (or the workspace, when generated)
    "build_name",      # the west build-dir NAME
    "id",              # the leaf id
    "zenoh_locator",   # authored isolation values, else empty
    "xrce_port",
    "cyclone_domain",
    "conf_files",
    "west_image",      # a single-package row's `-DNROS_IMAGE`
    "ws_dir",          # the workspace `nros build` is addressed from
    "nros_image",      # `<bringup>:<image>`
    "coord",           # `platform,lang,rmw`, from `row_coord`
    "build_only",      # "1": a build-only leaf; no test may run it
)


def index(name: str) -> int:
    return FIELDS.index(name)


def parse(record: str | list[str]) -> dict[str, str]:
    """One record (a line, or an already-split list) as `{column: value}`."""
    f = record.rstrip("\n").split("\x1f") if isinstance(record, str) else list(record)
    if len(f) != len(FIELDS):
        raise ValueError(
            f"west-leaves record has {len(f)} fields, the layout has {len(FIELDS)} "
            f"(scripts/lib/west_leaf_fields.py): {f!r}"
        )
    return dict(zip(FIELDS, f))
