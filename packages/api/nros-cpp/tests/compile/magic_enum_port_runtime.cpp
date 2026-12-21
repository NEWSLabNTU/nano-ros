// GitHub #7467 -- magic_enum 0.9.5 from the store, at the call sites Autoware
// uses, against known answers. A RUN: exits non-zero naming the first wrong
// value. Both include spellings are used, as a port may write either.
//
// The headers are upstream's, byte-identical to ROS Humble's 0.9.5 package, so
// this checks that nano-ros delivers them and that find_package reaches them,
// not a reimplementation.

#include <magic_enum.hpp>
#include <magic_enum/magic_enum.hpp>

#include <stdio.h>

namespace {

int failures = 0;

void check(const char* what, bool ok) {
    if (!ok) {
        fprintf(stderr, "FAIL %s\n", what);
        ++failures;
    }
}

enum class ControlMode { Manual, Autonomous, Emergency };
enum Flags { kNone = 0, kBrake = 1, kSteer = 2 };

} // namespace

int main() {
    check("enum_name", magic_enum::enum_name(ControlMode::Autonomous) == "Autonomous");
    check("enum_cast from a string",
          magic_enum::enum_cast<ControlMode>("Emergency") == ControlMode::Emergency);
    check("enum_cast of an unknown string", !magic_enum::enum_cast<ControlMode>("Idle").has_value());
    check("enum_cast from an integer", magic_enum::enum_cast<ControlMode>(1) == ControlMode::Autonomous);
    check("enum_count", magic_enum::enum_count<ControlMode>() == 3);
    constexpr auto values = magic_enum::enum_values<ControlMode>();
    check("enum_values", values.size() == 3 && values[0] == ControlMode::Manual &&
                             values[2] == ControlMode::Emergency);
    check("enum_integer", magic_enum::enum_integer(ControlMode::Emergency) == 2);
    check("enum_index", magic_enum::enum_index(ControlMode::Emergency) == 2);
    check("unscoped enum", magic_enum::enum_name(kSteer) == "kSteer");
    check("enum_contains", magic_enum::enum_contains<ControlMode>(2) &&
                               !magic_enum::enum_contains<ControlMode>(7));
    if (failures == 0) {
        printf("magic_enum: every value matches\n");
    }
    return failures == 0 ? 0 : 1;
}
