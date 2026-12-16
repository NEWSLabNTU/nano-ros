# No-op find module for autoware_lint_common — part of nano-ros's CMake
# package. Autoware packages name it as a `<test_depend>`; nothing of a test
# dependency is built for an image, so the find only needs to succeed
# (GitHub #6929).
set(autoware_lint_common_FOUND TRUE)
