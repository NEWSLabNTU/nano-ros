The range of generated-code versions a nano-ros tree accepts now lives in one
small file, `packages/core/nros-core/src/codegen_version.range`, and the CMake
configure, the `nros` CLI and the release scripts all read it the same way.
When the check cannot run, because the file is missing or the CLI cannot report
its version, the CMake configure now prints a line saying so instead of skipping
in silence. A malformed range file now stops the build on every path.
