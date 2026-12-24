# start_stop_entry_linux

GitHub #7640 — the start/stop entry shape on the `linux` board. The image
(`src/ss_bringup`, `[image.ss] entry_shape = "start-stop"`) is a staticlib,
`src/ss_entry`, exporting `nros_app_start` / `nros_app_stop`; `host/host.c` is
the foreign process that owns `main` and links it. Two sched tasks, each on a
thread nano-ros spawns: `talk` (the talker's timer) and `listen` (the listener's
subscription).

`build.sh <out-dir>` is the `fixture-script` builder's recipe for the
`start_stop_entry_linux` row: it stages this tree, runs `nros configure`, builds
the staticlib through the image's cargo settings and links the host.
`tests/linux_start_stop_entry.rs` runs the host against a router.

A second image, `src/idle_bringup` (`[image.idle]`, host `host-idle`), declares
no `[tasks.*]`: one idle listener, which runs as a single synthesized sched task
with no cadence. It has no entry in the tree: `nros build idle` generates one,
a staticlib because the image is start/stop, and `build.sh` links the archive
that build reports. The two images cover both entry roads.
