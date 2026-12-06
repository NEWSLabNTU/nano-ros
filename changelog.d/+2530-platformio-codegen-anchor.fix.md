The PlatformIO hook now checks that the `nros` CLI it found emits code the
nano-ros library accepts, and stops before generating anything when it does
not, naming the CLI, both versions and how to point the hook at the right CLI.
When either side cannot answer, the build goes on and the hook says what it
could not check.
