A workspace bringup can state `[system] entities = "census"` to size a Linux
image from what its program actually creates. When the image runs the
bringup's own program (its `entry`) and the bringup declares no components,
`nros build` builds that program for the host once, runs it to count its
publishers, subscriptions, services and timers, and sizes the image's pools
from the result, as it already does for a board image. A stock ROS 2 package
that builds its program with `add_executable` qualifies as it is. Without the
line a Linux image is sized as before.
