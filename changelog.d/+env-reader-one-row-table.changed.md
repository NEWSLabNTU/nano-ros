Run-time variables are read through one reader. The warning that a variable
overrides a value `system.toml` states (`ROS_DOMAIN_ID=7 overrides
system.toml's domain_id=42`) is printed once per process, under logger
`nros.env`. A NuttX image reads its task's environment like a Linux image
does, so `ROS_DOMAIN_ID` and the other identity variables override the
image's stated values there, and an app NSH starts sees what NSH's `set`
gave it. A C or C++ app on the NuttX make road can include `<nros/env.h>`.
A retired Cyclone DDS or XRCE variable now stops the session of the backend
it belongs to, instead of every image. Rust:
`BootConfigError` and `InitError` gain an `EnvRefused { name, reason }`
variant, for a variable nano-ros refuses to start with; a `match` over either
needs an arm for it.
