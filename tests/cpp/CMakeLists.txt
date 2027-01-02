# ------------------------------------------------------------------
# ctest labels
#
# Every test carries exactly one of two labels so CI (and headless
# dev machines) can pick the subset they can actually run — see the
# "*-nogpu" presets in CMakePresets.json, which exclude `gpu`:
#
#   ffi  Pure Rust <-> C++ FFI tests. Need nothing but the built
#        binary.
#   gpu  Need a Vulkan ICD (a real GPU driver, or a software one such
#        as lavapipe) and, for the surface/swapchain/render-loop
#        tests, a display server (Win32, an X server such as Xvfb,
#        or — for the Wayland test — a compositor).
#
# The editor tests additionally carry `editor`, and with it:
#
#   qt   Need the Qt runtime. The `*-nogpu` presets exclude `gpu|qt`, so
#        Windows and macOS - where the editor is not run yet - keep running
#        the `ffi` tests only.
#   gui  Need a Qt platform plugin that can open a window (on Linux, "xcb":
#        see cv_add_editor_run_test below) and so a display. validation.yml
#        (sanitizers, debugger) excludes `gui` as well as `gpu`, because its
#        runners have no display; the one editor test that needs only QtCore
#        (editor_project_service_test: `editor;qt`) does run there.
#
# CI runs the editor tests separately (`ctest -L editor`, under a virtual X
# server) and holds them back from the main run (`ctest -LE editor`). The loop
# at the end of this file refuses a test whose labels would send it to the
# wrong job: `editor` or `gui` without `qt`, and `gui` without `editor`.
#
# Set CV_REQUIRE_VALIDATION=1 when running the gpu tests to make the ones
# that check for validation errors (frame_sync_test, editor_render_smoke)
# fail if the Vulkan validation layer is not actually running — without it
# they pass on a machine that has no layer installed, having checked nothing.
#
# The timeout keeps a wedged driver or a missing display from hanging
# a whole CI run: Acquire/Present can block indefinitely otherwise.
# ------------------------------------------------------------------
#   unit Pure C++ tests that need nothing at all (no Rust library, no GPU,
#        no display), e.g. the header-only cv-math library.
set(CV_FFI_TEST_PROPERTIES LABELS "ffi")
set(CV_UNIT_TEST_PROPERTIES LABELS "unit")
set(CV_GPU_TEST_PROPERTIES LABELS "gpu" TIMEOUT 120)

# ------------------------------------------------------------------
# GoogleTest
# ------------------------------------------------------------------
find_package(GTest CONFIG REQUIRED)
include(GoogleTest)
add_subdirectory(support)

include(VulkanValidationLayer)
cv_vulkan_test_environment(CV_VULKAN_TEST_ENVIRONMENT)

# cv_discover_gtests(<target> <labels> [VARIANT <name>] [ENVIRONMENT <VAR=value>...])
#
# Registers every TEST of <target> as its own CTest test, named "<target>.<Suite>.<Case>" (so
# `ctest -R <target>` still selects them all). <labels> is a list, e.g. "editor;qt". A VARIANT registers
# the same binary again as "<target>_<name>.<Suite>.<Case>", with the extra ENVIRONMENT.
# PRE_TEST: the binary is listed when ctest starts, not as a post-build step, which would have to run
# it during the build without the DLL search path (Qt, ASan runtime) that the test run sets up.
# gtest_discover_tests() cannot pass list values through, so labels and environment are set by a script
# that ctest includes after the discovery. `gpu` tests get the Vulkan test environment like the others.
function(cv_discover_gtests target labels)
    cmake_parse_arguments(PARSE_ARGV 2 ARG "" "VARIANT" "ENVIRONMENT")
    if("editor" IN_LIST labels OR "gui" IN_LIST labels)
        if(NOT "qt" IN_LIST labels)
            message(FATAL_ERROR "cv_discover_gtests(${target}): 'editor' and 'gui' tests need the qt label too")
        endif()
    endif()

    set(name ${target})
    if(ARG_VARIANT)
        set(name ${target}_${ARG_VARIANT})
    else()
        target_link_libraries(${target} PRIVATE compiler_warnings cv_test::support)
    endif()

    set(environment ${ARG_ENVIRONMENT})
    set(timeout 60)
    if("gpu" IN_LIST labels)
        list(APPEND environment ${CV_VULKAN_TEST_ENVIRONMENT})
        set(timeout 120)
    endif()

    gtest_discover_tests(${target}
            TEST_PREFIX "${name}."
            TEST_LIST ${name}_gtests
            DISCOVERY_MODE PRE_TEST)

    set(properties "LABELS [==[${labels}]==] TIMEOUT ${timeout}")
    if(environment)
        string(APPEND properties " ENVIRONMENT [==[${environment}]==]")
    endif()
    set(script ${CMAKE_CURRENT_BINARY_DIR}/${name}_properties.cmake)
    file(WRITE ${script}
            "if(${name}_gtests)\n  set_tests_properties(\${${name}_gtests} PROPERTIES ${properties})\nendif()\n")
    set_property(DIRECTORY APPEND PROPERTY TEST_INCLUDE_FILES ${script})
endfunction()

# cv-math vs. the Rust `math` crate: same layout and same results as
# tests/math_golden/golden.txt (written by the Rust test cpp_golden).
add_executable(math_layout_test math_layout_test.cpp)
target_link_libraries(math_layout_test PRIVATE cv-math::cv-math GTest::gtest_main)
target_compile_definitions(math_layout_test PRIVATE
        CV_MATH_GOLDEN_FILE="${CMAKE_SOURCE_DIR}/tests/math_golden/golden.txt")
cv_discover_gtests(math_layout_test unit)

# Proves the full pipeline end to end: ffi (Rust) -> Corrosion ->
# cbindgen-generated header -> a linked, running C++ executable.
add_executable(ffi_smoke_test ffi_smoke_test.cpp)
target_link_libraries(ffi_smoke_test PRIVATE GTest::gtest_main)
link_ffi(ffi_smoke_test)
cv_discover_gtests(ffi_smoke_test ffi)

# Phase 7a proof: log-core/log-sinks FFI surface -- opaque Logger and
# DiagnosticBuilder handles, console + file sinks, runtime producer
# registration.
add_executable(ffi_logger_test ffi_logger_test.cpp)
target_link_libraries(ffi_logger_test PRIVATE compiler_warnings)
link_ffi(ffi_logger_test)

target_link_libraries(ffi_logger_test PRIVATE GTest::gtest_main)
cv_discover_gtests(ffi_logger_test ffi)

# Phase 7b proof: vfs FFI surface -- ffi_vfs_init() plus
# read_bytes/read_to_string/write_bytes/exists against the global
# VfsContext, and the thread-local last-error mechanism.
add_executable(ffi_vfs_test ffi_vfs_test.cpp)
target_link_libraries(ffi_vfs_test PRIVATE compiler_warnings)
link_ffi(ffi_vfs_test)

target_link_libraries(ffi_vfs_test PRIVATE GTest::gtest_main)
cv_discover_gtests(ffi_vfs_test ffi)

find_package(Threads REQUIRED)
add_executable(concurrency_test concurrency_test.cpp)
target_link_libraries(concurrency_test PRIVATE GTest::gtest_main Threads::Threads)
link_ffi(concurrency_test)
cv_discover_gtests(concurrency_test ffi)

# Phase 5 (platform) proof: cv-ffi's platform wrappers -- cv_ffi::platform::Info()
# and StandardDir() -- against the real Rust library, including the
# failure paths and the thread-local last-error message.
add_executable(cv_ffi_platform_test cv_ffi_platform_test.cpp)
target_link_libraries(cv_ffi_platform_test PRIVATE cv-ffi::cv-ffi compiler_warnings)

target_link_libraries(cv_ffi_platform_test PRIVATE GTest::gtest_main)
cv_discover_gtests(cv_ffi_platform_test ffi)

# Editor milestone E1 proof: cv-ffi's project wrappers -- cv_ffi::project::* -- against the real Rust
# library: Init/Shutdown, create/open/close, manifest, project and user settings, build configurations,
# recent projects, starting the VFS and the project events, with the stable CV-PROJ-* codes of the failures.
# Works on the real file system under the temporary directory; the list of recent projects is kept in memory.
add_executable(cv_ffi_project_test cv_ffi_project_test.cpp)
target_link_libraries(cv_ffi_project_test PRIVATE cv-ffi::cv-ffi compiler_warnings)

target_link_libraries(cv_ffi_project_test PRIVATE GTest::gtest_main)
cv_discover_gtests(cv_ffi_project_test ffi)

# Editor milestone E3 proof: editor::ProjectService and editor::RecentProjectsModel against the real project system:
# project events as Qt signals in order, state current when a signal is emitted, a failed call signals nothing, an event
# from another thread delivered on the service's thread, and the recent projects as a model. QtCore only (a
# QCoreApplication: no display, no GPU); the list of recent projects is in memory or in a file under the temporary
# directory.
if(TARGET editor_project)
    find_package(Qt6 REQUIRED COMPONENTS Core)
    add_executable(editor_project_service_test editor_project_service_test.cpp)
    target_link_libraries(editor_project_service_test PRIVATE editor_project Qt6::Core cv_test::qt_core_main)

    cv_discover_gtests(editor_project_service_test "editor;qt")
endif()

# Memory (M5) proof: cv-ffi's memory wrappers -- the per-tag counters,
# TrackedAllocation, the TrackingResource (std::pmr) allocation hook, budgets,
# the text report and the leak/budget report as log diagnostics -- against the
# real Rust library.
add_executable(cv_ffi_memory_test cv_ffi_memory_test.cpp)
target_link_libraries(cv_ffi_memory_test PRIVATE cv-ffi::cv-ffi compiler_warnings)

target_link_libraries(cv_ffi_memory_test PRIVATE GTest::gtest_main)
cv_discover_gtests(cv_ffi_memory_test ffi)

# Phase 10 (runtime integration) proof: cv-ffi's window event loop --
# cv_ffi::window::Run() and the Context -- against the real Rust library on
# the headless backend (no display needed): callback order, exit codes, the
# stale-context guard, an exception leaving a callback, and the key tables.
add_executable(cv_ffi_window_test cv_ffi_window_test.cpp)
target_link_libraries(cv_ffi_window_test PRIVATE cv-ffi::cv-ffi compiler_warnings)

target_link_libraries(cv_ffi_window_test PRIVATE GTest::gtest_main)
cv_discover_gtests(cv_ffi_window_test ffi)

# OOP plan milestone O10 proof: cv_ffi::scene against the real Rust library -- hierarchy and components of an ECS
# and of an OOP scene through the same calls, and a scene moved from one model to the other.
add_executable(cv_ffi_scene_test cv_ffi_scene_test.cpp)
target_link_libraries(cv_ffi_scene_test PRIVATE cv-ffi::cv-ffi compiler_warnings)

target_link_libraries(cv_ffi_scene_test PRIVATE GTest::gtest_main)
cv_discover_gtests(cv_ffi_scene_test ffi)

# Renderer M7 proof, part 1: the `.cvtex` texture file format and the built-in checker texture
# (renderer/TextureFile.hpp) - round trips, every way a file can be damaged, a header that lies about a
# huge size. Pure CPU: links the renderer library but never creates a device, so it needs no Vulkan
# ICD and is a plain unit test (it still only exists when the renderer is built).
if(BUILD_RENDERER)
    add_executable(texture_file_test texture_file_test.cpp)
    target_link_libraries(texture_file_test PRIVATE compiler_warnings renderer::renderer)
    target_link_libraries(texture_file_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(texture_file_test unit)
endif()

# Everything below needs the renderer library (and a Vulkan ICD at run time),
# so it is skipped when the renderer is not built (-DBUILD_RENDERER=OFF).
if(BUILD_RENDERER)

    # Phase 5.1 proof: RenderDevice abstraction -> VulkanRenderDevice bring-up
    # (instance/device/queues), selected device name logged, clean teardown.
    add_executable(renderer_device_test renderer_device_test.cpp)
    target_link_libraries(renderer_device_test PRIVATE compiler_warnings renderer::renderer)
    target_link_libraries(renderer_device_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(renderer_device_test gpu)

    # Phase 5.2 proof: RenderDevice::CreateBuffer() round-trip through VMA,
    # incl. move semantics, entirely via the Buffer/RenderDevice abstraction.
    add_executable(buffer_roundtrip_test buffer_roundtrip_test.cpp)
    target_link_libraries(buffer_roundtrip_test PRIVATE compiler_warnings renderer::renderer)
    target_link_libraries(buffer_roundtrip_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(buffer_roundtrip_test gpu)

    # Renderer M2 proof: RenderDevice::CreateShaderModule() and ShaderLoader --
    # SPIR-V header/stream checks, the file-then-built-in fallback with its
    # reason, name validation -- through an in-memory reader (no window, no VFS).
    add_executable(shader_loader_test shader_loader_test.cpp)
    target_link_libraries(shader_loader_test PRIVATE compiler_warnings renderer::renderer)
    target_link_libraries(shader_loader_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(shader_loader_test gpu)

    # Renderer M3 proof: RenderDevice::UploadBuffer()/CopyBuffer() and Buffer::Read() -- a
    # GpuOnly buffer filled through the staging buffer and read back byte for byte
    # (offsets, many small uploads, staging growth, an upload larger than the staging
    # maximum), every misuse refused with an error, DeviceLost after a simulated loss.
    add_executable(buffer_upload_test buffer_upload_test.cpp)
    target_link_libraries(buffer_upload_test PRIVATE compiler_warnings renderer::renderer)
    target_link_libraries(buffer_upload_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(buffer_upload_test gpu)

    # Renderer M4 proof: Image, Sampler and the image side of the staging path --
    # every format round-trips through UploadImage/CopyImageToBuffer, mip levels are
    # independent, GenerateMips matches a CPU box filter, a level larger than the
    # staging buffer is uploaded in bands, samplers of every kind, every misuse
    # refused, DeviceLost after a simulated loss.
    add_executable(image_test image_test.cpp)
    target_link_libraries(image_test PRIVATE compiler_warnings renderer::renderer)
    target_link_libraries(image_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(image_test gpu)

    # Renderer M7 proof, part 2: TextureLoader on a real device (no window, no VFS - the reader is an
    # in-memory map): built-in textures, `.cvtex` files in every format and with a stored mip chain read
    # back byte for byte, a missing/corrupt/truncated file falling back to the built-in texture with its
    # reason, invalid names, DeviceLost after a simulated loss (an error, not a fallback).
    add_executable(texture_loader_test texture_loader_test.cpp)
    target_link_libraries(texture_loader_test PRIVATE compiler_warnings renderer::renderer)
    target_link_libraries(texture_loader_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(texture_loader_test gpu)

    # Renderer M2 proof: the same loader behind renderer_vfs::MakeVfsShaderReader()
    # against the real Rust VFS (Development mode, temporary project) -- the
    # shader file under Assets/shaders wins over the built-in copy, bad files
    # fall back. Needs the Rust library AND a Vulkan ICD, so it carries `gpu`
    # (the label the "*-nogpu" presets exclude) like the other renderer tests.
    add_executable(renderer_vfs_shader_test renderer_vfs_shader_test.cpp)
    target_link_libraries(renderer_vfs_shader_test PRIVATE compiler_warnings renderer::vfs)
    target_link_libraries(renderer_vfs_shader_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(renderer_vfs_shader_test gpu)

    # Phase 5.3 proof: RenderDevice::CreateSurface() from a real native window
    # handle. Uses a dummy window this test creates itself (Win32/Xlib),
    # not Phase 6's Qt window.
    add_executable(surface_test surface_test.cpp)
    target_link_libraries(surface_test PRIVATE compiler_warnings renderer::renderer)
    if(WIN32)
        target_link_libraries(surface_test PRIVATE user32)
    elseif(UNIX AND NOT APPLE)
        find_package(X11 REQUIRED)
        target_link_libraries(surface_test PRIVATE X11::X11)
    endif()
    target_link_libraries(surface_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(surface_test gpu)

    # Phase 5.4 proof: RenderDevice::CreateSwapchain() built from a real
    # Surface's capabilities — image count logged, clean teardown.
    add_executable(swapchain_test swapchain_test.cpp)
    target_link_libraries(swapchain_test PRIVATE compiler_warnings renderer::renderer)
    if(WIN32)
        target_link_libraries(swapchain_test PRIVATE user32)
    elseif(UNIX AND NOT APPLE)
        find_package(X11 REQUIRED)
        target_link_libraries(swapchain_test PRIVATE X11::X11)
    endif()
    target_link_libraries(swapchain_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(swapchain_test gpu)

    # Phase 5.5 proof: acquire -> record a clear-color command buffer -> submit
    # -> present, entirely through the RenderDevice/Swapchain/CommandBuffer
    # abstraction. Single-shot (one frame, then closes), matching the plan.
    add_executable(render_loop_test render_loop_test.cpp)
    target_link_libraries(render_loop_test PRIVATE compiler_warnings renderer::renderer)
    if(WIN32)
        target_link_libraries(render_loop_test PRIVATE user32)
    elseif(UNIX AND NOT APPLE)
        find_package(X11 REQUIRED)
        target_link_libraries(render_loop_test PRIVATE X11::X11)
    endif()
    target_link_libraries(render_loop_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(render_loop_test gpu)

    # Phase 6.4 proof: FrameSync keeps 1, 2 and more-than-swapchain-images frames
    # in flight through hundreds of acquire/record/submit/present rounds with a
    # window resize in the middle, and fails on any validation-layer error
    # (renderer::ValidationErrorCount()). Also covers Swapchain::Acquire()'s
    # timeout (SwapchainStatus::NotReady) and FrameSync's misuse checks.
    add_executable(frame_sync_test frame_sync_test.cpp)
    target_link_libraries(frame_sync_test PRIVATE compiler_warnings renderer::renderer)
    if(WIN32)
        target_link_libraries(frame_sync_test PRIVATE user32)
    elseif(UNIX AND NOT APPLE)
        find_package(X11 REQUIRED)
        target_link_libraries(frame_sync_test PRIVATE X11::X11)
    endif()
    target_link_libraries(frame_sync_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(frame_sync_test gpu)

    # Graphics pass proof (Phase 10): depth-buffered swapchain, graphics pipeline from the built-in
    # colored-mesh shaders, vertex/index buffers, cv-math MVP via push constants, resize and
    # device-loss recovery; the validation layer must stay silent. Skips itself (exit 0) on a
    # device without Vulkan 1.3 dynamic rendering.
    add_executable(graphics_pass_test graphics_pass_test.cpp)
    target_link_libraries(graphics_pass_test PRIVATE compiler_warnings renderer::renderer cv-math::cv-math)
    if(WIN32)
        target_link_libraries(graphics_pass_test PRIVATE user32)
    elseif(UNIX AND NOT APPLE)
        find_package(X11 REQUIRED)
        target_link_libraries(graphics_pass_test PRIVATE X11::X11)
    endif()
    target_link_libraries(graphics_pass_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(graphics_pass_test gpu)

    # Renderer M5 proof, part 1 (needs no GPU work, but links the renderer): Slang reflection
    # -> ParameterLayoutDesc. The built-in shaders' reflection is parsed and its uniform/push
    # constant offsets are compared with offsetof/sizeof of the C++ mirror structs (the
    # math_layout_test pattern); unsupported or malformed reflection is rejected.
    add_executable(parameter_layout_test parameter_layout_test.cpp)
    target_link_libraries(parameter_layout_test PRIVATE compiler_warnings renderer::renderer)
    target_link_libraries(parameter_layout_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(parameter_layout_test unit)

    # Renderer M5 proof, part 2: ParameterLayout / ParameterBlock / UniformRing on a real
    # device (no window) - the setters' contract and every refusal, pool growth past one
    # descriptor pool, freed sets reused, blocks outliving their layout, per-frame regions
    # of the uniform ring.
    add_executable(parameter_block_test parameter_block_test.cpp)
    target_link_libraries(parameter_block_test PRIVATE compiler_warnings renderer::renderer)
    target_link_libraries(parameter_block_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(parameter_block_test gpu)

    # Renderer M5 proof, part 3: the whole descriptor path with pixel verification - the
    # textured_mesh Slang shader, two descriptor sets (a per-frame block over a UniformRing
    # slice + a long-lived texture/sampler block), push constants, the result read back with
    # CommandBuffer::CopySwapchainImageToBuffer() and compared with the expected colors;
    # per-frame pools and ring regions recycled over many frames. Skips itself (exit 0) on a
    # device without Vulkan 1.3 dynamic rendering.
    add_executable(descriptor_cube_test descriptor_cube_test.cpp)
    target_link_libraries(descriptor_cube_test PRIVATE compiler_warnings renderer::renderer cv-math::cv-math)
    if(WIN32)
        target_link_libraries(descriptor_cube_test PRIVATE user32)
    elseif(UNIX AND NOT APPLE)
        find_package(X11 REQUIRED)
        target_link_libraries(descriptor_cube_test PRIVATE X11::X11)
    endif()
    target_link_libraries(descriptor_cube_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(descriptor_cube_test gpu)

    # Renderer M6 proof, part 1: BindlessTable on a real device (no window) - capability
    # reporting, a table built from the shader reflection (binding numbers and array lengths come
    # from Slang), slot/handle/generation semantics, slots held back for the frames in flight,
    # capacity limits, update-after-bind layouts. The _no_bindless entry runs the same executable
    # with CV_RENDERER_NO_BINDLESS=1, which makes the device report no descriptor indexing: it must
    # then say Unsupported cleanly (the signal that selects the bound material path).
    add_executable(bindless_table_test bindless_table_test.cpp)
    target_link_libraries(bindless_table_test PRIVATE compiler_warnings renderer::renderer)
    target_link_libraries(bindless_table_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(bindless_table_test gpu)
    cv_discover_gtests(bindless_table_test gpu VARIANT no_bindless ENVIRONMENT CV_RENDERER_NO_BINDLESS=1)

    # Renderer M6 proof, part 2: the textured cube through every path the device offers - the
    # bound (M5) material path and, with descriptor indexing, the bindless path (indices into the
    # global tables), verified pixel by pixel and required to draw byte-identical images; many
    # frames in flight with both; a texture hot-swapped under a material that is not touched
    # (slot retired, held back, reused with a new generation, written while frames are in
    # flight). On a device without bindless support only the bound path runs - the fallback - and
    # the test still passes; the _no_bindless entry forces exactly that on any device.
    add_executable(bindless_cube_test bindless_cube_test.cpp)
    target_link_libraries(bindless_cube_test PRIVATE compiler_warnings renderer::renderer cv-math::cv-math)
    if(WIN32)
        target_link_libraries(bindless_cube_test PRIVATE user32)
    elseif(UNIX AND NOT APPLE)
        find_package(X11 REQUIRED)
        target_link_libraries(bindless_cube_test PRIVATE X11::X11)
    endif()
    target_link_libraries(bindless_cube_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(bindless_cube_test gpu)
    cv_discover_gtests(bindless_cube_test gpu VARIANT no_bindless ENVIRONMENT CV_RENDERER_NO_BINDLESS=1)

    # Renderer M7 proof, part 3: renderer::TexturedMeshPass - the textured cube the editor viewport and the
    # runtime draw with - on the bound and on the picked (bindless where available) descriptor path,
    # verified pixel by pixel and required to draw identical images; shader files handed in by a reader are
    # used when they fit and replaced by the built-in pair, with a reason, when they do not; a texture file
    # that cannot be used falls back to the built-in checker; a lost device and the rebuild on a new device.
    # The _no_bindless entry forces the bound path on any device (the legacy-barrier entry is added below).
    add_executable(textured_mesh_pass_test textured_mesh_pass_test.cpp)
    target_link_libraries(textured_mesh_pass_test PRIVATE compiler_warnings renderer::renderer cv-math::cv-math)
    if(WIN32)
        target_link_libraries(textured_mesh_pass_test PRIVATE user32)
    elseif(UNIX AND NOT APPLE)
        find_package(X11 REQUIRED)
        target_link_libraries(textured_mesh_pass_test PRIVATE X11::X11)
    endif()
    target_link_libraries(textured_mesh_pass_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(textured_mesh_pass_test gpu)
    cv_discover_gtests(textured_mesh_pass_test gpu VARIANT no_bindless ENVIRONMENT CV_RENDERER_NO_BINDLESS=1)

    # Renderer M7 proof, part 4: the same pass with its shader and texture loaded through the REAL Rust VFS
    # (renderer_vfs readers, a temporary project): no VFS / an empty project fall back to the built-ins, the
    # project's files are used on both paths and verified pixel by pixel, damaged files fall back with a
    # reason, and the rebuild after a lost device loads the files again. Needs the Rust library, a Vulkan ICD
    # and a display, like the other windowed renderer tests.
    add_executable(textured_mesh_vfs_test textured_mesh_vfs_test.cpp)
    target_link_libraries(textured_mesh_vfs_test PRIVATE compiler_warnings renderer::vfs cv-math::cv-math)
    if(WIN32)
        target_link_libraries(textured_mesh_vfs_test PRIVATE user32)
    elseif(UNIX AND NOT APPLE)
        find_package(X11 REQUIRED)
        target_link_libraries(textured_mesh_vfs_test PRIVATE X11::X11)
    endif()
    target_link_libraries(textured_mesh_vfs_test PRIVATE GTest::gtest_main)
    cv_discover_gtests(textured_mesh_vfs_test gpu)

    # Renderer M3 proof: the legacy barrier path. The renderer records its barriers with
    # Vulkan 1.3 synchronization2 (vkCmdPipelineBarrier2); only a device without that
    # feature takes the legacy vkCmdPipelineBarrier path, which a 1.3 driver would never
    # exercise on its own. CV_RENDERER_LEGACY_BARRIERS=1 forces it, so the same three
    # executables that cover every barrier site (buffer and image uploads, mip generation,
    # ClearColor, the graphics pass, the swapchain readback of descriptor_cube_test) run once
    # more through the fallback.
    foreach(legacy_barrier_test buffer_upload_test image_test frame_sync_test graphics_pass_test descriptor_cube_test bindless_cube_test textured_mesh_pass_test)
        cv_discover_gtests(${legacy_barrier_test} gpu
                VARIANT legacy_barriers ENVIRONMENT CV_RENDERER_LEGACY_BARRIERS=1)
    endforeach()

    # Phase 5 (Wayland milestone) proof: the same single-shot render loop as
    # render_loop_test.cpp above, but through a real wl_surface instead of
    # Xlib. Only built when Wayland is actually compiled into `renderer`
    # (RENDERER_ENABLE_WAYLAND, see renderer/CMakeLists.txt) — Wayland has
    # no Win32/macOS equivalent, unlike the Xlib tests above. Needs a real
    # libwayland-client (unlike the renderer itself, which only needs
    # vulkan_wayland.h's own forward-declared wl_display/wl_surface — see
    # that file's comments) because this test actually calls into it to
    # connect to a compositor and create a surface.
    #
    # The target keeps the name `wayland_render_loop_test` (that's what the
    # CI workflows and run-with-weston-headless.sh refer to), while the
    # source file is named wayland_renderer_loop_test.cpp.
    if(UNIX AND NOT APPLE AND RENDERER_ENABLE_WAYLAND)
        find_package(PkgConfig REQUIRED)
        pkg_check_modules(WaylandClient REQUIRED IMPORTED_TARGET wayland-client)

        add_executable(wayland_render_loop_test wayland_renderer_loop_test.cpp)
        target_link_libraries(wayland_render_loop_test PRIVATE compiler_warnings renderer::renderer PkgConfig::WaylandClient)
        # One GTest scenario, started through the script that brings up a compositor first.
        target_link_libraries(wayland_render_loop_test PRIVATE GTest::gtest_main cv_test::support)

        # wl_display_connect() needs an actual compositor listening on
        # WAYLAND_DISPLAY — there's no display-less equivalent of Xlib's
        # "just open the existing X server" trick above.
        # run-with-weston-headless.sh (next to this file) spins up a
        # throwaway headless Weston instance around the test binary for
        # exactly that reason; running the binary directly (like every
        # other add_test() here) would just fail wherever no compositor
        # happens to already be running.
        add_test(NAME wayland_render_loop_test
                COMMAND bash "${CMAKE_CURRENT_SOURCE_DIR}/run-with-weston-headless.sh"
                "$<TARGET_FILE:wayland_render_loop_test>")
        set_tests_properties(wayland_render_loop_test PROPERTIES LABELS "gpu;wayland" TIMEOUT 120)
    endif()

    # Phase 6.4 proof, through the real Qt window: the editor renders 120 frames
    # into its viewport, is resized half-way (the swapchain must follow), quits by
    # itself and finds no validation errors after tearing everything down — see
    # EditorWindow::enableSmokeTest(). Only exists when the editor is built.
    #
    # Linux runs it on Qt's "xcb" platform (X11; under Xvfb in CI), which is the
    # only platform the editor's native-window bridge supports there. That needs
    # the vcpkg Qt build to ship the xcb platform plugin and the system to have
    # its runtime libraries (libxcb-cursor0, ...): if either is missing this is
    # the test that says so.
    if(TARGET editor)
        add_test(NAME editor_render_smoke COMMAND editor --smoke-frames 120)
        set_tests_properties(editor_render_smoke PROPERTIES LABELS "gpu;editor;qt;gui" TIMEOUT 120)
        if(UNIX AND NOT APPLE)
            set_property(TEST editor_render_smoke APPEND PROPERTY ENVIRONMENT "QT_QPA_PLATFORM=xcb")
        endif()

        # Same, but a quarter of the way through the device is made to report DeviceLost (as after
        # a driver reset): the renderer must rebuild everything on a new device exactly once and
        # keep rendering to the end.
        add_test(NAME editor_device_loss_smoke COMMAND editor --smoke-frames 120 --simulate-device-loss)
        set_tests_properties(editor_device_loss_smoke PROPERTIES LABELS "gpu;editor;qt;gui" TIMEOUT 120)
        if(UNIX AND NOT APPLE)
            set_property(TEST editor_device_loss_smoke APPEND PROPERTY ENVIRONMENT "QT_QPA_PLATFORM=xcb")
        endif()

        # Renderer M7 proof, the editor side: the editor opens a project (`--project`, through the project system
        # and then the real VFS; E2 - m7_project_tool creates it with cv_ffi::project::Create) whose
        # Assets hold the textured-mesh shaders and a texture - written by m7_project_tool as a ctest fixture,
        # so no binary file lives in the repository - and must end up drawing with the shader AND the texture
        # from those files (--expect-project-assets: none fell back to a built-in). The second entry also
        # loses the device: the rebuild has to load the files again. On a device without dynamic rendering
        # there is no scene to check and both pass without exercising the files.
        add_executable(m7_project_tool m7_project_tool.cpp)
        target_link_libraries(m7_project_tool PRIVATE compiler_warnings renderer::renderer cv-ffi::cv-ffi)
        set(CV_M7_PROJECT_DIR ${CMAKE_CURRENT_BINARY_DIR}/m7_project)
        add_test(NAME m7_project_setup COMMAND m7_project_tool ${CV_M7_PROJECT_DIR})
        set_tests_properties(m7_project_setup PROPERTIES LABELS "unit" FIXTURES_SETUP m7_project)

        # --no-recents: the tests must not read or write the user's own list of recent projects. The tests that
        # open the fixture project share its folder (and, since E2, its Logs/ folder, where the editor's file log
        # goes), so they hold one lock and never run at the same time.
        add_test(NAME editor_project_smoke
                COMMAND editor --project ${CV_M7_PROJECT_DIR} --no-recents --smoke-frames 120 --expect-project-assets)
        add_test(NAME editor_project_device_loss_smoke
                COMMAND editor --project ${CV_M7_PROJECT_DIR} --no-recents --smoke-frames 120 --simulate-device-loss --expect-project-assets)
        foreach(_cv_project_test editor_project_smoke editor_project_device_loss_smoke)
            set_tests_properties(${_cv_project_test} PROPERTIES LABELS "gpu;editor;qt;gui" TIMEOUT 120 FIXTURES_REQUIRED m7_project
                    RESOURCE_LOCK m7_project_dir)
            if(UNIX AND NOT APPLE)
                set_property(TEST ${_cv_project_test} APPEND PROPERTY ENVIRONMENT "QT_QPA_PLATFORM=xcb")
            endif()
        endforeach()
        unset(_cv_project_test)

        # Editor milestone E2 proof: how the editor starts with `--project` through the project system. These check
        # the exit code AND the message (ExpectRun.cmake): a project that cannot be opened ends the process with the
        # stable CV-PROJ-* code in the message and an exit code that says what kind of failure it was (64 usage,
        # 65 the project's files are wrong or too new, 66 no such project or unreadable). The first five never get as
        # far as a window or a device; the last also needs the fixture project and a GPU: it opens it with an explicit
        # file for the list of recent projects and checks that the list was written and that the project's Logs/
        # folder (the editor's file log sink) exists afterwards.
        set(CV_E2_DIR ${CMAKE_CURRENT_BINARY_DIR}/e2_projects)
        file(MAKE_DIRECTORY ${CV_E2_DIR}/empty)
        file(WRITE ${CV_E2_DIR}/broken/Broken.coreproject "this is not a manifest\n")

        function(cv_add_editor_run_test name)
            cmake_parse_arguments(ARG "" "EXIT;OUTPUT;LABELS;TIMEOUT" "ARGS;CLEAN;EXPECT_PATHS;FIXTURES;LOCK" ${ARGN})
            string(JOIN "|" _command $<TARGET_FILE:editor> ${ARG_ARGS})
            set(_options "-DCOMMAND=${_command}" "-DEXPECT_EXIT=${ARG_EXIT}")
            if(ARG_OUTPUT)
                list(APPEND _options "-DEXPECT_OUTPUT=${ARG_OUTPUT}")
            endif()
            if(ARG_CLEAN)
                string(JOIN "|" _clean ${ARG_CLEAN})
                list(APPEND _options "-DCLEAN_PATHS=${_clean}")
            endif()
            if(ARG_EXPECT_PATHS)
                string(JOIN "|" _paths ${ARG_EXPECT_PATHS})
                list(APPEND _options "-DEXPECT_PATHS=${_paths}")
            endif()
            add_test(NAME ${name}
                    COMMAND ${CMAKE_COMMAND} ${_options} -P ${CMAKE_CURRENT_SOURCE_DIR}/ExpectRun.cmake)
            if(NOT ARG_LABELS)
                set(ARG_LABELS "editor;qt;gui")
            endif()
            if(NOT ARG_TIMEOUT)
                set(ARG_TIMEOUT 60)
            endif()
            set_tests_properties(${name} PROPERTIES LABELS "${ARG_LABELS}" TIMEOUT ${ARG_TIMEOUT})
            if(ARG_FIXTURES)
                set_tests_properties(${name} PROPERTIES FIXTURES_REQUIRED "${ARG_FIXTURES}")
            endif()
            if(ARG_LOCK)
                set_tests_properties(${name} PROPERTIES RESOURCE_LOCK "${ARG_LOCK}")
            endif()
            # ThreadSanitizer: these tests render nothing, and Qt's offscreen platform keeps the
            # uninstrumented X11 libraries (each a source of false reports) out of the process. The
            # coverage run uses it too, so that it needs no display.
            if(CV_SANITIZE MATCHES "thread" OR CV_COVERAGE)
                set_property(TEST ${name} APPEND PROPERTY ENVIRONMENT "QT_QPA_PLATFORM=offscreen")
            elseif(UNIX AND NOT APPLE)
                set_property(TEST ${name} APPEND PROPERTY ENVIRONMENT "QT_QPA_PLATFORM=xcb")
            endif()
        endfunction()

        cv_add_editor_run_test(editor_project_missing
                EXIT 66 OUTPUT "does not exist"
                ARGS --project ${CV_E2_DIR}/no-such-project --no-recents)
        cv_add_editor_run_test(editor_project_not_a_project
                EXIT 66 OUTPUT "CV-PROJ-LOCATE-0001"
                ARGS --project ${CV_E2_DIR}/empty --no-recents)
        cv_add_editor_run_test(editor_project_bad_manifest
                EXIT 65 OUTPUT "CV-PROJ-FORMAT"
                ARGS --project ${CV_E2_DIR}/broken --no-recents)
        cv_add_editor_run_test(editor_project_recents_options_conflict
                EXIT 64 OUTPUT "cannot be used together"
                ARGS --project ${CV_E2_DIR}/empty --no-recents --recents-file ${CV_E2_DIR}/recents-never.json)
        cv_add_editor_run_test(editor_recents_option_without_project
                EXIT 64 OUTPUT "need a project to open"
                ARGS --no-recents --smoke-frames 5)
        # Editor milestone E4 proof: the welcome screen and the New Project dialog, driven the way their buttons do
        # (WelcomeSmokeTest.cpp): input rules, create and its failure, opening a project (missing, not a project, clean,
        # with warnings and Continue / Back), forget / remove missing / clear, and both dialogs rendered once. Needs a Qt
        # platform but no GPU; the list of recent projects is in memory and the work is in a temporary folder.
        cv_add_editor_run_test(editor_welcome_smoke
                EXIT 0 OUTPUT "welcome smoke: all checks passed"
                ARGS --smoke-welcome)
        # Editor milestone E5 proof: the project shell (ShellSmokeTest.cpp) on a project in a temporary folder with the VFS
        # started: the File and View menus, the Project dock listing the project's folders through the VFS one level at a
        # time, the status bar, Open Recent, and every way to another project filling in the restart request (never switching
        # in place) - including New Project, where the project manager has moved on and the panel must not. Needs a Qt
        # platform, no GPU. It starts the VFS, so it is a process of its own.
        cv_add_editor_run_test(editor_shell_smoke
                EXIT 0 OUTPUT "shell smoke: all checks passed"
                ARGS --smoke-shell)
        # Editor milestone E6 proof: the Project Settings dialog (SettingsSmokeTest.cpp) on a project in a temporary folder: what each
        # tab shows and saves (manifest, project and user settings, the effective settings, the build configuration of each
        # platform), the project events, edits kept and the wrong field marked (with the CV-PROJ-* code) when a value is refused,
        # a failing tab not stopping the others, edits of one platform surviving a switch to another, Revert, and every tab rendered.
        # Needs a Qt platform, no GPU, no VFS.
        cv_add_editor_run_test(editor_settings_smoke
                EXIT 0 OUTPUT "settings smoke: all checks passed"
                ARGS --smoke-settings)
        cv_add_editor_run_test(editor_smoke_screens_conflict
                EXIT 64 OUTPUT "cannot be combined with each other"
                ARGS --smoke-settings --smoke-shell)
        cv_add_editor_run_test(editor_open_option_conflict
                EXIT 64 OUTPUT "--open cannot be combined"
                ARGS --open ${CV_E2_DIR}/empty --project ${CV_E2_DIR}/empty)
        # Editor milestone E7 proof, part 1: --open is what the editor starts itself with after a project switch, so it must work
        # without a person too. With --smoke-frames nobody can answer the welcome screen: a project that cannot be opened ends the
        # test with the project system's code (exit 66).
        cv_add_editor_run_test(editor_open_smoke_failure
                EXIT 66 OUTPUT "CV-PROJ-LOCATE-0001"
                ARGS --open ${CV_E2_DIR}/empty --no-recents --smoke-frames 5)
        cv_add_editor_run_test(editor_welcome_smoke_options_conflict
                EXIT 64 OUTPUT "cannot be combined"
                ARGS --smoke-welcome --no-welcome)
        cv_add_editor_run_test(editor_project_recents_and_logs
                EXIT 0 LABELS "gpu;editor;qt;gui" TIMEOUT 120
                ARGS --project ${CV_M7_PROJECT_DIR} --recents-file ${CV_E2_DIR}/recents.json --smoke-frames 30
                CLEAN ${CV_E2_DIR}/recents.json ${CV_M7_PROJECT_DIR}/Logs
                EXPECT_PATHS ${CV_E2_DIR}/recents.json ${CV_M7_PROJECT_DIR}/Logs
                FIXTURES m7_project LOCK m7_project_dir)

        # Editor milestone E7 proof, part 2: the project that a switch opens - through --open and the welcome code, not --project -
        # renders with its own shader and texture (the editor exits with code 7 if the scene fell back to a built-in one), also after a
        # lost device, in the window with the menus and the Project dock.
        cv_add_editor_run_test(editor_open_smoke
                EXIT 0 LABELS "gpu;editor;qt;gui" TIMEOUT 120
                ARGS --open ${CV_M7_PROJECT_DIR} --no-recents --smoke-frames 120 --expect-project-assets
                FIXTURES m7_project LOCK m7_project_dir)
        cv_add_editor_run_test(editor_open_device_loss_smoke
                EXIT 0 LABELS "gpu;editor;qt;gui" TIMEOUT 120
                ARGS --open ${CV_M7_PROJECT_DIR} --no-recents --smoke-frames 120 --simulate-device-loss --expect-project-assets
                FIXTURES m7_project LOCK m7_project_dir)
    endif()

endif()

# ------------------------------------------------------------------
# Environment of the GPU tests: find the vcpkg validation layer, keep OBS's
# implicit Vulkan layer out (see cmake/VulkanValidationLayer.cmake). Runs last so
# it covers every test defined above.
# ------------------------------------------------------------------
get_property(_cv_all_tests DIRECTORY PROPERTY TESTS)
foreach(_cv_test IN LISTS _cv_all_tests)
    get_test_property(${_cv_test} LABELS _cv_labels)
    if(_cv_labels MATCHES "(^|;)gpu(;|$)")
        set_property(TEST ${_cv_test} APPEND PROPERTY ENVIRONMENT ${CV_VULKAN_TEST_ENVIRONMENT})
    endif()

    # The label policy (see the top of this file): a test that needs Qt and does not say so would run - and fail - on the
    # Windows/macOS `*-nogpu` jobs; a window-opening test that does not say `gui` would run - and fail - in validation.yml.
    if(_cv_labels MATCHES "(^|;)(editor|gui)(;|$)" AND NOT _cv_labels MATCHES "(^|;)qt(;|$)")
        message(FATAL_ERROR "tests/cpp: test '${_cv_test}' is labelled 'editor' or 'gui' but not 'qt' (labels: ${_cv_labels})")
    endif()
    if(_cv_labels MATCHES "(^|;)gui(;|$)" AND NOT _cv_labels MATCHES "(^|;)editor(;|$)")
        message(FATAL_ERROR "tests/cpp: test '${_cv_test}' is labelled 'gui' but not 'editor' (labels: ${_cv_labels})")
    endif()
endforeach()
unset(_cv_all_tests)
unset(_cv_test)
unset(_cv_labels)
