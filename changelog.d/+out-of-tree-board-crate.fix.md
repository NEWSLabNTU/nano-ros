A board crate kept outside nano-ros, in the user's own repository, now builds:
its build script finds the nano-ros tree through `NROS_SOURCE_DIR`, which
`nros build` writes into every image's cargo settings. It used to look for the
tree only above its own directory and panic. The out-of-tree board check now
copies its fixture outside the checkout, so it builds the way a user's
repository does.
