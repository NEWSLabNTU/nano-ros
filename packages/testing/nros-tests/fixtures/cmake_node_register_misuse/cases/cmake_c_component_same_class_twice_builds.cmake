# Case `cmake_c_component_same_class_twice_builds` — see ../CMakeLists.txt.
#
# #6131's negative control: the refusal compares CLASSES. One C class
# registered twice in its package (a second executable for the same node) is
# one component and one seam, so it passes. A refusal that fired on every second
# registration would satisfy the refused case just as well.
set(VERDICT_PROJECT r5f_chatter)
macro(verdict_body)
    _nros_refuse_second_c_component(talker r5f_chatter::Talker)
    _nros_refuse_second_c_component(talker_again r5f_chatter::Talker)
    message(STATUS "VERDICT: one C class registered twice passed")
endmacro()
