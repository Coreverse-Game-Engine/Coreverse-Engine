# Runs a command and checks how it ended; used (through `cmake -P`) by the editor start-up tests, which have to
# check an exit code *and* a message, something CTest properties cannot do together (PASS_REGULAR_EXPRESSION makes
# CTest ignore the exit code).
#
#   cmake -DCOMMAND=<program>|<arg>|... -DEXPECT_EXIT=<code> [-DEXPECT_OUTPUT=<regex>]
#         [-DCLEAN_PATHS=<path>|...] [-DEXPECT_PATHS=<path>|...] -P ExpectRun.cmake
#
# `|` separates the items of a list (a `;` would be split by CMake before it gets here). CLEAN_PATHS are removed before
# the run; EXPECT_PATHS must exist after it. The output is stdout and stderr together.
cmake_minimum_required(VERSION 3.20)

foreach(_var COMMAND CLEAN_PATHS EXPECT_PATHS)
    if(DEFINED ${_var})
        string(REPLACE "|" ";" ${_var} "${${_var}}")
    endif()
endforeach()
if(NOT DEFINED COMMAND)
    message(FATAL_ERROR "ExpectRun.cmake: -DCOMMAND is required")
endif()
if(NOT DEFINED EXPECT_EXIT)
    set(EXPECT_EXIT 0)
endif()

foreach(_path IN LISTS CLEAN_PATHS)
    file(REMOVE_RECURSE "${_path}")
endforeach()

# Qt on Windows sends qWarning()/qCritical() to OutputDebugString, not stderr, when the process has no
# console (e.g. started under lldb by the C++ validation), which leaves the captured output empty.
set(ENV{QT_FORCE_STDERR_LOGGING} "1")

execute_process(
    COMMAND ${COMMAND}
    RESULT_VARIABLE _code
    OUTPUT_VARIABLE _out
    ERROR_VARIABLE _err
    TIMEOUT 100
)
set(_output "${_out}${_err}")

set(_problems "")
if(NOT "${_code}" STREQUAL "${EXPECT_EXIT}")
    string(APPEND _problems "exit code is '${_code}', expected '${EXPECT_EXIT}'\n")
endif()
if(DEFINED EXPECT_OUTPUT AND NOT _output MATCHES "${EXPECT_OUTPUT}")
    string(APPEND _problems "the output does not match '${EXPECT_OUTPUT}'\n")
endif()
foreach(_path IN LISTS EXPECT_PATHS)
    if(NOT EXISTS "${_path}")
        string(APPEND _problems "'${_path}' does not exist after the run\n")
    endif()
endforeach()

if(NOT _problems STREQUAL "")
    message(FATAL_ERROR "${_problems}command: ${COMMAND}\n--- output ---\n${_output}")
endif()
message(STATUS "ok: exit ${_code}")
