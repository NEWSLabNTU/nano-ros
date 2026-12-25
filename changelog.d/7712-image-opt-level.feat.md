An image can state its own optimisation level: `[image.<id>] opt_level = "z"`
(or `0`–`3`, `"s"`) in `system.toml` applies over whichever profile the image
builds with, on the cargo, cmake and west roads, and build scripts compiling C
see it as `OPT_LEVEL`. A `CARGO_PROFILE_NROS_*_OPT_LEVEL` variable, which those
roads silently ignored, now stops the build and names this setting.
