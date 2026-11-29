/* cmake/ubsan_win_crt_shim.c
 *
 * Link shim for UBSan + static CRT (/MT) with clang-cl on Windows. See cmake/Sanitizers.cmake.
 *
 * LLVM's compiler-rt for Windows is built against the DYNAMIC CRT since LLVM 19, so
 * clang_rt.ubsan_standalone-<arch>.lib imports its CRT functions (__imp_<name>). With /MT the
 * CRT is linked statically (libucrt.lib), which has no import entries, and lld-link fails with
 *
 *     lld-link: error: undefined symbol: __declspec(dllimport) _stricmp
 *
 * lld resolves most of the other __imp_ references itself (warning LNK4217: "locally defined
 * symbol imported"), but not _stricmp. This object defines the missing import pointer and
 * points it at the statically linked function, so no DLL CRT is pulled into the executable.
 *
 * Only built for UBSan on Windows with a static CRT.
 */
#include <string.h>

int(__cdecl* __imp__stricmp)(const char*, const char*) = _stricmp;
