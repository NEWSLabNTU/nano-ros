Run-time variables are read through one reader. The warning that a variable
overrides a value `system.toml` states (`ROS_DOMAIN_ID=7 overrides
system.toml's domain_id=42`) is printed once per process, under logger
`nros.env`. A ROS 2 variable nano-ros does not read (`ROS_LOCALHOST_ONLY`,
`ROS_LOG_DIR`, `ROS_HOME`, the discovery-range and loan variables, ...)
prints one notice when it is set. A NuttX image reads its task's environment
like a Linux image does, so `ROS_DOMAIN_ID` and the other identity variables
override the image's stated values there. A retired Cyclone DDS or XRCE
variable now stops the session of the backend it belongs to, instead of every
image.
