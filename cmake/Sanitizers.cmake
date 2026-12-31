# cmake/Sanitizers.cmake
# Opt-in AddressSanitizer / UndefinedBehaviorSanitizer / ThreadSanitizer for every C++ target.
#
#   cmake ... -DCV_SANITIZE=address              # ASan
#   cmake ... -DCV_SANITIZE=undefined            # UBSan
#   cmake ... "-DCV_SANITIZE=address;undefined"  # both (',' works as well)
#   cmake ... -DCV_SANITIZE=thread               # TSan (Linux, macOS; not together with ASan)
#
# Use this instead of putting -fsanitize=... into CMAKE_CXX_FLAGS /
# CMAKE_EXE_LINKER_FLAGS on the command line. With clang-cl that does not work:
#
#   * CMake links with lld-link directly (not through the clang-cl driver), so
#     "-fsanitize=..." in the linker flags is ignored ("ignoring unknown
#     argument") and the sanitizer runtime libraries are never linked:
#         lld-link: error: undefined symbol: __asan_init
#   * The compiler check in project() already fails for the same reason, long
#     before any project file runs.
#   * Setting CMAKE_CXX_FLAGS on the command line also REPLACES CMake's
#     default flags, which drops /EHsc: "cannot use 'try' with exceptions
#     disabled".
#
# This file runs after project(), adds the compile flags, and for clang-cl links
# the runtime libraries from the compiler's resource directory the way the
# driver would.
#
# CV_SANITIZE_RECOVER (default OFF): let UBSan continue after a finding instead
# of aborting at the first one.

set(CV_SANITIZE "" CACHE STRING "Sanitizers to enable: address, undefined, thread (list or comma separated)")
option(CV_SANITIZE_RECOVER "Let UBSan report and continue instead of aborting" OFF)

set(_cv_san "${CV_SANITIZE}")
string(REPLACE "," ";" _cv_san "${_cv_san}")
list(REMOVE_DUPLICATES _cv_san)
list(REMOVE_ITEM _cv_san "")

if(NOT _cv_san)
    unset(_cv_san)
    return()
endif()

foreach(_cv_item IN LISTS _cv_san)
    if(NOT _cv_item MATCHES "^(address|undefined|thread)$")
        message(FATAL_ERROR "CV_SANITIZE: unknown sanitizer '${_cv_item}' (supported: address, undefined, thread)")
    endif()
endforeach()
unset(_cv_item)

if("thread" IN_LIST _cv_san)
    if("address" IN_LIST _cv_san)
        message(FATAL_ERROR "CV_SANITIZE: 'thread' and 'address' cannot be combined")
    endif()
    if(MSVC OR WIN32)
        message(FATAL_ERROR "CV_SANITIZE: ThreadSanitizer is not available on Windows (use Linux, e.g. WSL2)")
    endif()
endif()

list(JOIN _cv_san "," _cv_san_csv)

if(NOT CMAKE_CXX_COMPILER_ID MATCHES "Clang|GNU")
    message(FATAL_ERROR "CV_SANITIZE needs Clang, clang-cl or GCC (compiler is ${CMAKE_CXX_COMPILER_ID})")
endif()

set(_cv_has_asan FALSE)
set(_cv_has_ubsan FALSE)
if("address" IN_LIST _cv_san)
    set(_cv_has_asan TRUE)
endif()
if("undefined" IN_LIST _cv_san)
    set(_cv_has_ubsan TRUE)
endif()

# ------------------------------------------------------------------
# GNU-style drivers (clang, gcc, Apple Clang): the driver does the linking.
# ------------------------------------------------------------------
if(NOT MSVC)
    add_compile_options(-fsanitize=${_cv_san_csv} -fno-omit-frame-pointer)
    add_link_options(-fsanitize=${_cv_san_csv})
    if(_cv_has_ubsan AND NOT CV_SANITIZE_RECOVER)
        add_compile_options(-fno-sanitize-recover=undefined)
    endif()
    message(STATUS "Coreverse: sanitizers enabled: ${_cv_san_csv}")
    return()
endif()

# ------------------------------------------------------------------
# clang-cl: compile flags + explicit runtime libraries for lld-link.
# ------------------------------------------------------------------
if(NOT CMAKE_CXX_COMPILER_ID STREQUAL "Clang")
    message(FATAL_ERROR "CV_SANITIZE on Windows needs clang-cl (cl.exe is not supported by this module)")
endif()

# Architecture suffix used by the compiler-rt libraries.
if(CMAKE_SYSTEM_PROCESSOR MATCHES "ARM64|aarch64|arm64")
    set(_cv_arch "aarch64")
else()
    set(_cv_arch "x86_64")
endif()

# <resource dir>/lib/windows holds clang_rt.*.lib
set(_cv_resource_dir "")
foreach(_cv_query "/clang:-print-resource-dir" "-print-resource-dir")
    if(NOT _cv_resource_dir)
        execute_process(
                COMMAND "${CMAKE_CXX_COMPILER}" ${_cv_query}
                OUTPUT_VARIABLE _cv_resource_dir
                OUTPUT_STRIP_TRAILING_WHITESPACE
                ERROR_QUIET
                RESULT_VARIABLE _cv_rc)
        if(NOT _cv_rc EQUAL 0)
            set(_cv_resource_dir "")
        endif()
    endif()
endforeach()
unset(_cv_query)
unset(_cv_rc)
if(NOT _cv_resource_dir)
    message(FATAL_ERROR "CV_SANITIZE: could not ask ${CMAKE_CXX_COMPILER} for its resource directory")
endif()
file(TO_CMAKE_PATH "${_cv_resource_dir}" _cv_resource_dir)
set(_cv_rt_dir "${_cv_resource_dir}/lib/windows")

# Static CRT (/MT) or dynamic CRT (/MD)? Decides which ASan thunk library is needed.
set(_cv_dynamic_crt TRUE)
if(DEFINED CMAKE_MSVC_RUNTIME_LIBRARY AND NOT CMAKE_MSVC_RUNTIME_LIBRARY STREQUAL ""
        AND NOT CMAKE_MSVC_RUNTIME_LIBRARY MATCHES "DLL")
    set(_cv_dynamic_crt FALSE)
endif()

set(_cv_link_args "/INCREMENTAL:NO" "/LIBPATH:${_cv_rt_dir}")
set(_cv_needed_libs)

function(_cv_runtime_lib out name)
    set(_path "${_cv_rt_dir}/clang_rt.${name}-${_cv_arch}.lib")
    if(NOT EXISTS "${_path}")
        message(FATAL_ERROR
                "CV_SANITIZE: ${_path} does not exist. This LLVM installation does not ship the "
                "'${name}' sanitizer runtime for ${_cv_arch} (dynamic CRT: ${_cv_dynamic_crt}; "
                "CMAKE_MSVC_RUNTIME_LIBRARY='${CMAKE_MSVC_RUNTIME_LIBRARY}'). "
                "Libraries present in ${_cv_rt_dir}: see the directory listing for clang_rt.*.lib.")
    endif()
    set(${out} "${_path}" PARENT_SCOPE)
endfunction()

if(_cv_has_asan)
    # The ASan runtime DLL must be the one that matches the import library we link against.
    # Windows looks into the executable's own directory FIRST and only then into PATH, where
    # the Visual Studio developer prompt puts MSVC's own (different, older) copy of
    # clang_rt.asan_dynamic-<arch>.dll in front of LLVM's. A mismatch ends every test with
    #     0xC0000139 STATUS_ENTRYPOINT_NOT_FOUND
    # before main() runs. Placing LLVM's DLL next to the binaries makes the result independent
    # of PATH. (Configure-time copy; the file is only rewritten when it changed.)
    set(_cv_asan_dll "${_cv_rt_dir}/clang_rt.asan_dynamic-${_cv_arch}.dll")
    if(EXISTS "${_cv_asan_dll}")
        file(MAKE_DIRECTORY "${CMAKE_BINARY_DIR}/bin")
        file(COPY "${_cv_asan_dll}" DESTINATION "${CMAKE_BINARY_DIR}/bin")
        message(STATUS "CV_SANITIZE: copied ${_cv_asan_dll} to ${CMAKE_BINARY_DIR}/bin")
    else()
        message(WARNING "CV_SANITIZE: ${_cv_asan_dll} not found; the ASan executables need it on PATH.")
    endif()
    unset(_cv_asan_dll)

    # LLVM 19 and newer (llvm/llvm-project#81677, "Eliminate the static asan runtime on
    # windows") ship ONE ASan runtime, the DLL clang_rt.asan_dynamic-<arch>.dll, for BOTH
    # CRTs. The old static runtime (clang_rt.asan-<arch>.lib + clang_rt.asan_cxx-<arch>.lib,
    # used for /MT) no longer exists. What differs per CRT is only the thunk library that
    # is linked whole next to the import library clang_rt.asan_dynamic-<arch>.lib:
    #     /MD  ->  asan_dynamic_runtime_thunk
    #     /MT  ->  asan_static_runtime_thunk
    # In both cases the DLL must be on PATH when the program runs (the runner scripts
    # take care of that; the directory is exported as CV_SANITIZER_RUNTIME_DIR).
    if(_cv_dynamic_crt)
        _cv_runtime_lib(_cv_asan_dyn "asan_dynamic")
        _cv_runtime_lib(_cv_asan_thunk "asan_dynamic_runtime_thunk")
        list(APPEND _cv_link_args "${_cv_asan_dyn}" "/WHOLEARCHIVE:${_cv_asan_thunk}")
        set(CV_SANITIZER_RUNTIME_DIR "${_cv_rt_dir}" CACHE INTERNAL "Directory with the sanitizer runtime DLLs")
    elseif(EXISTS "${_cv_rt_dir}/clang_rt.asan_static_runtime_thunk-${_cv_arch}.lib")
        # /MT, LLVM >= 19: the DLL runtime plus the static-CRT thunk.
        _cv_runtime_lib(_cv_asan_dyn "asan_dynamic")
        _cv_runtime_lib(_cv_asan_thunk "asan_static_runtime_thunk")
        list(APPEND _cv_link_args "${_cv_asan_dyn}" "/WHOLEARCHIVE:${_cv_asan_thunk}")
        set(CV_SANITIZER_RUNTIME_DIR "${_cv_rt_dir}" CACHE INTERNAL "Directory with the sanitizer runtime DLLs")
    else()
        # /MT, LLVM <= 18: the old static runtime, linked whole so the interceptors are not dropped.
        _cv_runtime_lib(_cv_asan "asan")
        _cv_runtime_lib(_cv_asan_cxx "asan_cxx")
        list(APPEND _cv_link_args "/WHOLEARCHIVE:${_cv_asan}" "/WHOLEARCHIVE:${_cv_asan_cxx}")
        # Newer LLVM splits out the instrumentation helpers; the driver adds it when present.
        if(EXISTS "${_cv_rt_dir}/clang_rt.asan_static-${_cv_arch}.lib")
            list(APPEND _cv_link_args "${_cv_rt_dir}/clang_rt.asan_static-${_cv_arch}.lib")
        endif()
    endif()
endif()

if(_cv_has_ubsan)
    _cv_runtime_lib(_cv_ubsan "ubsan_standalone")
    _cv_runtime_lib(_cv_ubsan_cxx "ubsan_standalone_cxx")
    list(APPEND _cv_link_args "/WHOLEARCHIVE:${_cv_ubsan}" "/WHOLEARCHIVE:${_cv_ubsan_cxx}")

    # The UBSan runtime of LLVM >= 19 is built against the dynamic CRT, so with /MT the link
    # fails with "undefined symbol: __declspec(dllimport) _stricmp". The shim defines that
    # import pointer (see cmake/ubsan_win_crt_shim.c). link_libraries() adds it to every
    # target created after this point.
    if(NOT _cv_dynamic_crt)
        get_property(_cv_languages GLOBAL PROPERTY ENABLED_LANGUAGES)
        if(NOT "C" IN_LIST _cv_languages)
            message(FATAL_ERROR "CV_SANITIZE=undefined with the static CRT needs the C language enabled (project(... C CXX))")
        endif()
        add_library(cv_ubsan_crt_shim STATIC "${CMAKE_CURRENT_LIST_DIR}/ubsan_win_crt_shim.c")
        link_libraries(cv_ubsan_crt_shim)
        unset(_cv_languages)
    endif()
endif()

if(_cv_has_asan)
    # With -fsanitize=address the MSVC STL annotates std::string / std::vector storage and
    # records that choice with #pragma detect_mismatch("annotate_string"/"annotate_vector").
    # Objects built without ASan (the vcpkg Qt plugins) carry the value 0, ours would carry 1:
    #     lld-link: error: /failifmismatch: mismatch detected for 'annotate_string'
    # Turning the annotations off everywhere gives the same value in all objects.
    #
    # MSVC STL 14.51 (Visual Studio 2026) added the same mechanism for std::optional
    # ("annotate_optional"). The vcpkg Qt plugin objects carry 0, our objects 1:
    #     lld-link: error: /failifmismatch: mismatch detected for 'annotate_optional'
    # CV_ASAN_STL_DISABLE_DEFINES lists every annotation switch; add a new name there
    # if a future STL introduces another "annotate_*" mismatch. Unknown macros are harmless.
    set(CV_ASAN_STL_DISABLE_DEFINES
        _DISABLE_STRING_ANNOTATION
        _DISABLE_VECTOR_ANNOTATION
        _DISABLE_OPTIONAL_ANNOTATION
        CACHE STRING "MSVC STL ASan annotation switches defined for every target under CV_SANITIZE=address")
    add_compile_definitions(${CV_ASAN_STL_DISABLE_DEFINES})
endif()

# Compile side. clang-cl has no -fno-omit-frame-pointer ("unknown argument
# ignored"); its spelling is /Oy-.
add_compile_options(-fsanitize=${_cv_san_csv} /Oy-)
if(_cv_has_ubsan AND NOT CV_SANITIZE_RECOVER)
    add_compile_options(-fno-sanitize-recover=undefined)
endif()

# clang-cl (MS ABI) + -fsanitize=undefined reports, for std::visit with an overload set of
# lambdas (RuntimeApp.cpp, `Overloaded`):
#     runtime error: member call on address ... with insufficient space for an object of
#     type '(lambda ...)'
# The callee is an EMPTY lambda base class: in the MS layout it occupies zero bytes at the
# very end of the Overloaded temporary, so the object-size check sees 0 bytes left for a
# 1-byte class. Nothing is read or written, so this is a false positive. Only that one
# check is turned off; null, alignment, vptr, shift, signed-integer-overflow, bounds, ...
# stay active. -DCV_SANITIZE_OBJECT_SIZE=ON brings it back.
option(CV_SANITIZE_OBJECT_SIZE "Keep UBSan -fsanitize=object-size on clang-cl (false positives on empty bases)" OFF)
if(_cv_has_ubsan AND NOT CV_SANITIZE_OBJECT_SIZE)
    add_compile_options(-fno-sanitize=object-size)
endif()

# /RTC (Debug) is rejected together with ASan.
foreach(_cv_var CMAKE_C_FLAGS_DEBUG CMAKE_CXX_FLAGS_DEBUG)
    if(DEFINED ${_cv_var})
        string(REGEX REPLACE "[-/]RTC[1csu]+" "" ${_cv_var} "${${_cv_var}}")
    endif()
endforeach()
unset(_cv_var)

add_link_options(${_cv_link_args})

message(STATUS "Coreverse: sanitizers enabled: ${_cv_san_csv} (runtime: ${_cv_rt_dir}, dynamic CRT: ${_cv_dynamic_crt})")

unset(_cv_san)
unset(_cv_san_csv)
unset(_cv_has_asan)
unset(_cv_has_ubsan)
unset(_cv_arch)
unset(_cv_resource_dir)
unset(_cv_rt_dir)
unset(_cv_dynamic_crt)
unset(_cv_link_args)
