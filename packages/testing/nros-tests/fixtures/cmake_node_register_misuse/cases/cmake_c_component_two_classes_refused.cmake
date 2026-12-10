# Case `cmake_c_component_two_classes_refused` — see ../CMakeLists.txt.
#
# #6131: a C component's entry points are keyed on the PACKAGE
# (`__nros_c_component_<pkg>_create` / `_configure`), so a package with two C
# component classes linked silently and ran the first class twice. The second
# class is refused at configure, naming both.
set(VERDICT_PROJECT r5f_chatter)
macro(verdict_body)
    _nros_refuse_second_c_component(talker r5f_chatter::Talker)
    _nros_refuse_second_c_component(listener r5f_chatter::Listener)
    message(STATUS "VERDICT: the second C component class was not refused")
endmacro()
