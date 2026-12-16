// GitHub #6940 -- `rclcpp::FixedSequence<T, N>` and `rclcpp::HeapSequence<T>`
// answer `std::vector`'s read API, because upstream rosidl maps a sequence to a
// `std::vector` and ported code reads it that way (Autoware's
// command_mode_decider writes `if (msg.items.size() == 0) return;`):
// `size()`, `empty()`, `at()`, `front()`, `back()`, `clear()`.
//
// Built in BOTH configurations (with and without `NROS_CPP_STD`): a capped
// sequence is what a freestanding image's messages use.
//
// Also pinned: the element count moved from a `size` member to `size_`, and
// the struct is the C layout the runtime shares (`{ uint32_t; T[N] }` and
// `{ T*; size_t; size_t }`), so these asserts hold the layout, not a name.
//
// Run with the argument `oob`, it calls `at()` past the end and must NOT
// return: `just check cpp-runtime` requires a non-zero, signalled exit.

#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>

#include <rclcpp/fixed_sequence.hpp>
#include <rclcpp/heap_sequence.hpp>

extern "C" void nros_app_register_backends(void) {}

namespace {

using Fixed4 = rclcpp::FixedSequence<int32_t, 4>;
using HeapI32 = rclcpp::HeapSequence<int32_t>;

struct FixedLayout {
    uint32_t size;
    int32_t data[4];
};
static_assert(sizeof(rclcpp::FixedSequence<int32_t, 4>) == sizeof(FixedLayout),
              "FixedSequence's C layout moved");
static_assert(offsetof(Fixed4, size_) == offsetof(FixedLayout, size),
              "FixedSequence's element count moved");
static_assert(offsetof(Fixed4, data) == offsetof(FixedLayout, data),
              "FixedSequence's elements moved");

struct HeapLayout {
    int32_t* data;
    size_t size;
    size_t capacity;
};
static_assert(sizeof(rclcpp::HeapSequence<int32_t>) == sizeof(HeapLayout),
              "HeapSequence's C layout moved");
static_assert(offsetof(HeapI32, size_) == offsetof(HeapLayout, size),
              "HeapSequence's element count moved");

int failures = 0;

void check(bool ok, const char* what) {
    if (!ok) {
        std::fprintf(stderr, "FAIL: %s\n", what);
        ++failures;
    }
}

template <typename Seq> void exercise(Seq& s, const char* name) {
    char what[96];
    std::snprintf(what, sizeof(what), "%s: a new sequence is empty", name);
    check(s.empty() && s.size() == 0, what);
    s.push_back(7);
    s.push_back(8);
    s.push_back(9);
    std::snprintf(what, sizeof(what), "%s: size() counts the elements", name);
    check(!s.empty() && s.size() == 3 && s.length() == 3, what);
    std::snprintf(what, sizeof(what), "%s: at / front / back read them", name);
    check(s.at(0) == 7 && s.at(2) == 9 && s.front() == 7 && s.back() == 9, what);
    s.at(1) = 80;
    s.back() = 90;
    std::snprintf(what, sizeof(what), "%s: at / back write through", name);
    check(s[1] == 80 && s[2] == 90, what);
    // Upstream's idiom, verbatim in shape.
    std::snprintf(what, sizeof(what), "%s: `if (seq.size() == 0)` reads as std::vector", name);
    check(!(s.size() == 0), what);
    s.clear();
    std::snprintf(what, sizeof(what), "%s: clear() leaves it empty", name);
    check(s.empty() && s.size() == 0 && s.begin() == s.end(), what);
    s.push_back(1);
    std::snprintf(what, sizeof(what), "%s: usable after clear()", name);
    check(s.size() == 1 && s.front() == 1, what);
}

} // namespace

int main(int argc, char** argv) {
    rclcpp::FixedSequence<int32_t, 4> fixed;
    rclcpp::HeapSequence<int32_t> heap;
    if (argc > 1 && std::strcmp(argv[1], "oob") == 0) {
        fixed.push_back(1);
        std::printf("reading index 1 of a 1-element sequence\n");
        std::fflush(stdout);
        volatile int32_t v = fixed.at(1); // must not return
        std::printf("at() past the end returned %d\n", static_cast<int>(v));
        return 0;
    }
    exercise(fixed, "FixedSequence");
    exercise(heap, "HeapSequence");
    const rclcpp::FixedSequence<int32_t, 4>& cfixed = fixed;
    check(cfixed.size() == 1 && cfixed.at(0) == 1 && cfixed.front() == cfixed.back(),
          "the const overloads answer the same");
    if (failures != 0) {
        std::fprintf(stderr, "sequence_vector_api_runtime: %d failure(s)\n", failures);
        return 1;
    }
    std::printf("sequence_vector_api_runtime: OK\n");
    return 0;
}
