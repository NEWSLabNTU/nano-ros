// GitHub #7075 -- what nano-ros's tl_expected computes, against known answers
// (RFC-0156 D7). A RUN: exits non-zero naming the first wrong value.
//
// Parity: this file compiles unchanged against ROS Humble's own
// `tl_expected/expected.hpp` (1.3.2) and passes there too (measured), so each
// check is a statement about upstream's behaviour. The member-pointer cases go
// through `detail::invoke`, the one place nano-ros's header differs from
// upstream's. Negative controls, measured: making `nros_mem_call_`'s
// member-function overload for an object call through `*` instead fails to
// compile this file (18 errors), and deleting its data-member overload for an
// object fails it too (12).

#include <tl_expected/expected.hpp>

#include <stdio.h>

namespace {

int failures = 0;

void check(const char* what, bool ok) {
    if (!ok) {
        fprintf(stderr, "FAIL %s\n", what);
        ++failures;
    }
}

struct Reading {
    int raw;
    int scaled() const { return raw * 10; }
    int plus(int k) const { return raw + k; }
};

tl::expected<int, int> parse(int x) {
    if (x < 0) return tl::make_unexpected(-x);
    return x * 2;
}

} // namespace

int main() {
    // Value and error states.
    const tl::expected<int, int> ok = 21;
    const tl::expected<int, int> bad = tl::make_unexpected(7);
    check("has_value", ok.has_value() && static_cast<bool>(ok) && !bad.has_value());
    check("value", ok.value() == 21 && *ok == 21);
    check("error", bad.error() == 7);
    check("value_or", bad.value_or(-1) == -1 && ok.value_or(-1) == 21);

    // map / and_then / or_else / map_error, with lambdas.
    check("map", ok.map([](int v) { return v + 1; }).value() == 22);
    check("map on error keeps error", bad.map([](int v) { return v + 1; }).error() == 7);
    check("and_then", ok.and_then(parse).value() == 42);
    check("and_then error", tl::expected<int, int>(-3).and_then(parse).error() == 3);
    check("map_error", bad.map_error([](int e) { return e * 3; }).error() == 21);
    check("or_else",
          bad.or_else([](int e) { return tl::expected<int, int>(e + 100); }).value() == 107);

    // Pointer-to-member callables: the INVOKE path nano-ros re-implements.
    const tl::expected<Reading, int> reading = Reading{4};
    check("map(&T::member_function)", reading.map(&Reading::scaled).value() == 40);
    check("map(&T::data_member)", reading.map(&Reading::raw).value() == 4);
    const Reading r{5};
    const tl::expected<const Reading*, int> pointer = &r;
    check("map(&T::member_function) through a pointer", pointer.map(&Reading::scaled).value() == 50);
    check("map(&T::data_member) through a pointer", pointer.map(&Reading::raw).value() == 5);
    check("tl::detail::invoke with arguments", tl::detail::invoke(&Reading::plus, r, 3) == 8);

    // Comparisons, emplace, swap, and expected<void, E>.
    check("== value", ok == 21 && ok != 22);
    check("== unexpected", bad == tl::make_unexpected(7));
    tl::expected<int, int> a = 1;
    tl::expected<int, int> b = tl::make_unexpected(2);
    a.swap(b);
    check("swap", !a.has_value() && a.error() == 2 && b.value() == 1);
    a.emplace(9);
    check("emplace", a.value() == 9);
    tl::expected<void, int> done;
    tl::expected<void, int> failed = tl::make_unexpected(5);
    check("expected<void>", done.has_value() && failed.error() == 5);
    check("expected<void>::map", done.map([]() { return 3; }).value() == 3);

    if (failures != 0) {
        fprintf(stderr, "tl_expected port: %d check(s) failed\n", failures);
        return 1;
    }
    printf("tl_expected port: every value matches\n");
    return 0;
}
