// GitHub #7075 -- nano-ros's `tl_expected`, by both of its include paths,
// parsed for a freestanding target (RFC-0156 D5): `just check cpp-runtime`
// compiles this `-ffreestanding`, and `-nostdinc++` against each minimal
// libcpp shim, with -Werror. Upstream's header fails there on <functional>.
// `tl_expected_port_runtime.cpp` checks values.
#include <tl/expected.hpp>
#include <tl_expected/expected.hpp>

namespace {
struct Reading {
    int raw;
    int scaled() const { return raw * 10; }
};
} // namespace

int nros_tl_expected_freestanding_probe() {
    const tl::expected<Reading, int> r = Reading{4};
    const tl::expected<int, int> bad = tl::make_unexpected(3);
    return r.map(&Reading::scaled).value_or(0) == 40 && !bad ? 0 : 1;
}
