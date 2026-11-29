# PreferMsvcMt.cmake -- pick the MSVC manifest tool (mt.exe) for clang-cl builds.
#
# Include this BEFORE project(): CMake looks CMAKE_MT up while it identifies
# the compiler, and a value that is already in the cache is never searched for
# again.
#
# Why: for the MSVC-ABI Clang (clang-cl + lld-link) CMake finds the manifest
# tool next to the compiler first, i.e. LLVM's `llvm-mt`, before it looks at
# PATH, where the Visual Studio / Windows SDK `mt.exe` lives. The manifest
# llvm-mt embeds in a Qt executable (editor.exe) is not accepted by Windows'
# side-by-side loader ("bad command" / the process cannot even start), so the
# ctest tests that launch the editor fail although everything links. mt.exe
# from the Windows SDK, which is what the MSVC build uses, does not have that
# problem.
#
# An explicit -DCMAKE_MT=<something other than llvm-mt> always wins. A CMAKE_MT
# that already points at llvm-mt (typically left in an existing build
# directory's cache by an earlier configure, before this module existed) is
# replaced, so an old build directory does not have to be deleted. Set
# -DCV_ALLOW_LLVM_MT=ON to keep llvm-mt on purpose.
# Nothing happens on non-Windows hosts, for any compiler other than clang-cl,
# and when no mt.exe can be found (a warning is printed in that case).

option(CV_ALLOW_LLVM_MT "Keep llvm-mt as the manifest tool for clang-cl (not recommended)" OFF)

if(NOT CMAKE_HOST_WIN32 OR CV_ALLOW_LLVM_MT)
    return()
endif()

# A usable CMAKE_MT that is not llvm-mt was chosen on purpose: leave it alone.
if(CMAKE_MT AND NOT CMAKE_MT MATCHES "llvm-mt")
    return()
endif()

set(_cv_cxx "${CMAKE_CXX_COMPILER}")
if(NOT _cv_cxx AND DEFINED ENV{CXX})
    set(_cv_cxx "$ENV{CXX}")
endif()
get_filename_component(_cv_cxx_name "${_cv_cxx}" NAME_WE)
string(TOLOWER "${_cv_cxx_name}" _cv_cxx_name)

if(NOT _cv_cxx_name STREQUAL "clang-cl")
    unset(_cv_cxx)
    unset(_cv_cxx_name)
    return()
endif()

# 1. The Visual Studio developer environment puts the Windows SDK's mt.exe on
#    PATH (vcvarsall.bat, "x64 Native Tools" prompt, configure-windows.ps1).
#    LLVM ships no tool called mt.exe, so this cannot find llvm-mt.
find_program(CV_MSVC_MT NAMES mt.exe DOC "MSVC manifest tool (Windows SDK mt.exe)")

# 2. Not launched from a developer prompt: take the newest x64 mt.exe of an
#    installed Windows 10/11 SDK.
if(NOT CV_MSVC_MT)
    set(_cv_sdk_roots "")
    foreach(_cv_var "ProgramFiles(x86)" "ProgramFiles")
        if(DEFINED ENV{${_cv_var}})
            list(APPEND _cv_sdk_roots "$ENV{${_cv_var}}/Windows Kits/10/bin")
        endif()
    endforeach()
    if(DEFINED ENV{WindowsSdkDir})
        list(APPEND _cv_sdk_roots "$ENV{WindowsSdkDir}/bin")
    endif()

    set(_cv_candidates "")
    foreach(_cv_root IN LISTS _cv_sdk_roots)
        file(GLOB _cv_found "${_cv_root}/*/x64/mt.exe")
        list(APPEND _cv_candidates ${_cv_found})
    endforeach()
    if(_cv_candidates)
        # The directory names are SDK versions (10.0.22621.0, ...): sort them
        # naturally and take the last one.
        list(SORT _cv_candidates COMPARE NATURAL)
        list(GET _cv_candidates -1 _cv_best)
        set(CV_MSVC_MT "${_cv_best}" CACHE FILEPATH "MSVC manifest tool (Windows SDK mt.exe)" FORCE)
    endif()
    unset(_cv_sdk_roots)
    unset(_cv_var)
    unset(_cv_root)
    unset(_cv_found)
    unset(_cv_candidates)
    unset(_cv_best)
endif()

if(CV_MSVC_MT)
    # FORCE: replaces a stale llvm-mt left in the cache by an earlier configure.
    set(CMAKE_MT "${CV_MSVC_MT}" CACHE FILEPATH "Manifest tool (MSVC mt.exe, not llvm-mt)" FORCE)
    message(STATUS "Coreverse: clang-cl uses the MSVC manifest tool ${CMAKE_MT}")
else()
    message(WARNING
        "Coreverse: clang-cl would embed manifests with llvm-mt, but the Windows SDK's mt.exe was not found. "
        "Executables with a manifest (editor.exe) may fail to start with an SxS error. Configure from a Visual "
        "Studio developer prompt (devkit/scripts/configure-windows.ps1) or pass -DCMAKE_MT=<path to mt.exe>.")
endif()

unset(_cv_cxx)
unset(_cv_cxx_name)
