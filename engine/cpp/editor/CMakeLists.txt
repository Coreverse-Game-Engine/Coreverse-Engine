# editor: Qt6 executable.
#
# Phase 6.1 brought up a bare QApplication + QMainWindow and proved the
# Qt6/CMake/FFI chain end to end (window title from a real
# ffi_build_info_string() call), deliberately WITHOUT linking `renderer`,
# to isolate failure domains one at a time (Qt/CMake -> native window
# bridge -> FFI -> Vulkan surface) instead of debugging all four at once.
#
# Phase 6.2 adds the native-window bridge (NativeWindowBridge, one
# implementation per platform) and the viewport widget it describes;
# Phase 6.3 links `renderer` and lets ViewportRenderer own the device,
# surface and swapchain for that widget.
#
# Phase 7c moves every direct ffi.h call (ffi_build_info_string, the
# Logger/DiagnosticBuilder/VFS calls) behind cv-ffi (engine/cpp/ffi-cpp) --
# this target links that instead of calling link_ffi(editor)/including
# ffi.h itself now.
#
# Qt6 comes from vcpkg (qtbase[widgets] in vcpkg.json), so the vcpkg
# toolchain finds it — no QT6_DIR / CMAKE_PREFIX_PATH needed.
find_package(Qt6 REQUIRED COMPONENTS Core Gui Widgets)

if(NOT TARGET renderer::renderer)
    message(FATAL_ERROR "The editor presents through the renderer library: enable BUILD_RENDERER (or disable BUILD_EDITOR).")
endif()

if(NOT TARGET renderer::vfs)
    message(FATAL_ERROR "The editor loads the scene's shader and texture through the VFS (renderer-vfs), which the root CMakeLists.txt adds whenever the editor and the renderer are both built.")
endif()

if(NOT TARGET cv-ffi::cv-ffi)
    message(FATAL_ERROR "The editor talks to the VFS/logger through cv-ffi, which BUILD_EDITOR should have already added (see the root CMakeLists.txt).")
endif()

# Editor milestone E3: the editor's door to the project system - ProjectService (the project manager, the open
# project's state, the project events as Qt signals) and RecentProjectsModel (the list of recent projects) - is a
# library of its own: it needs QtCore and cv-ffi only, so its test (tests/cpp/editor_project_service_test) runs
# without a display or a GPU.
add_library(editor_project STATIC
        src/project/ProjectService.cpp
        src/project/ProjectService.hpp
        src/project/RecentProjectsModel.cpp
        src/project/RecentProjectsModel.hpp
)
set_target_properties(editor_project PROPERTIES AUTOMOC ON POSITION_INDEPENDENT_CODE ON)
target_include_directories(editor_project PUBLIC src)
target_compile_features(editor_project PUBLIC cxx_std_23)
target_link_libraries(editor_project
        PUBLIC
        cv-ffi::cv-ffi
        Qt6::Core
        PRIVATE
        compiler_warnings
)

# Editor milestones E4 to E7: the project screens - WelcomeDialog (recent projects, New Project, Open Folder, Open Project File),
# NewProjectDialog and the delegate that draws the list; ProjectShell (File and View menus, status bar entry, switching
# projects by restarting) and ProjectPanel (the Project dock) and ProjectSettingsDialog - on top of ProjectService. QtWidgets, no renderer, no GPU.
add_library(editor_ui STATIC
        src/ui/NewProjectDialog.cpp
        src/ui/NewProjectDialog.hpp
        src/ui/RecentProjectDelegate.cpp
        src/ui/RecentProjectDelegate.hpp
        src/ui/UnsavedChangesGuard.cpp
        src/ui/UnsavedChangesGuard.hpp
        src/ui/ProjectPanel.cpp
        src/ui/ProjectPanel.hpp
        src/ui/ProjectSettingsDialog.cpp
        src/ui/ProjectSettingsDialog.hpp
        src/ui/ProjectShell.cpp
        src/ui/ProjectShell.hpp
        src/ui/WelcomeDialog.cpp
        src/ui/WelcomeDialog.hpp
)
set_target_properties(editor_ui PROPERTIES AUTOMOC ON POSITION_INDEPENDENT_CODE ON)
target_include_directories(editor_ui PUBLIC src)
target_compile_features(editor_ui PUBLIC cxx_std_23)
target_link_libraries(editor_ui
        PUBLIC
        editor_project
        Qt6::Widgets
        PRIVATE
        compiler_warnings
)

set(EDITOR_SOURCES
        src/main.cpp
        src/EditorWindow.cpp
        src/EditorWindow.hpp
        src/NativeWindowBridge.hpp
        src/ViewportRenderer.cpp
        src/ViewportRenderer.hpp
        src/ViewportWidget.cpp
        src/ViewportWidget.hpp
        src/SettingsSmokeTest.cpp
        src/SettingsSmokeTest.hpp
        src/ShellSmokeTest.cpp
        src/ShellSmokeTest.hpp
        src/WelcomeSmokeTest.cpp
        src/WelcomeSmokeTest.hpp
)

# Exactly one NativeWindowBridge implementation per platform. Each keeps its
# platform headers (windows.h, Xlib, AppKit) out of every other file.
if(WIN32)
    list(APPEND EDITOR_SOURCES src/NativeWindowBridge_win32.cpp)
elseif(APPLE)
    # AppKit/QuartzCore are Objective-C: no way to reach them from plain C++.
    enable_language(OBJCXX)
    list(APPEND EDITOR_SOURCES src/NativeWindowBridge_macos.mm)
    set_source_files_properties(src/NativeWindowBridge_macos.mm PROPERTIES COMPILE_OPTIONS "-fobjc-arc")
elseif(UNIX)
    # Needs Xlib (see NativeWindowBridge_x11.cpp). Linked by name instead of
    # through find_package(X11 REQUIRED), like the renderer's own Xlib
    # support: the headers are only needed when compiling, and a
    # configure-time check would make any configure fail on a machine that
    # installs the X11 dev packages only after it (CI's Bootstrap step does
    # a configure of its own before cpp.yml installs them).
    list(APPEND EDITOR_SOURCES src/NativeWindowBridge_x11.cpp)
else()
    message(FATAL_ERROR "The editor has no NativeWindowBridge implementation for this platform.")
endif()

# qt_add_executable (not plain add_executable): vcpkg's x64-linux and
# arm64-osx triplets build Qt statically, and only qt_add_executable
# finalizes the target so Qt's default platform plugin (xcb / cocoa) is
# imported and linked. For a shared Qt (x64-windows) it behaves the same.
qt_add_executable(editor ${EDITOR_SOURCES})

# AUTOMOC scoped to this target only — EditorWindow, ViewportWidget and
# ViewportRenderer use Q_OBJECT, so their moc'd sources need generating;
# nothing else in the project uses Qt so this stays off the global
# CMAKE_AUTOMOC.
set_target_properties(editor PROPERTIES AUTOMOC ON)

target_include_directories(editor PRIVATE src)

target_compile_features(editor PUBLIC cxx_std_23)

target_link_libraries(editor
        PRIVATE
        compiler_warnings
        editor_project
        editor_ui
        renderer::renderer
        renderer::vfs
        cv-ffi::cv-ffi
        cv-math::cv-math
        Qt6::Core
        Qt6::Gui
        Qt6::Widgets
)

# Windows + shared Qt (vcpkg x64-windows): the platform plugin (qwindows.dll /
# qwindowsd.dll) is a separate DLL that Qt loads at run time from
# <exe dir>/platforms or from QT_PLUGIN_PATH / QT_QPA_PLATFORM_PLUGIN_PATH.
# vcpkg's app-local deployment copies the Qt *libraries* next to the executable
# but not the plugins, so editor.exe (and with it the editor ctest tests) failed
# with "no Qt platform plugin could be initialized" unless those variables were
# exported by hand (MSVC and clang-cl alike). Copying the plugins next to the
# executable after every build makes `ctest` and a double-clicked editor.exe
# work without any environment setup. The generator expressions pick
# qwindowsd.dll for Debug and qwindows.dll for Release.
# Static Qt (x64-windows-static) links the plugin into the executable instead;
# its plugin targets are STATIC_LIBRARY, so nothing is copied there.
function(cv_deploy_qt_plugin plugin_target plugin_dir)
    if(NOT TARGET ${plugin_target})
        return()
    endif()
    get_target_property(_cv_plugin_type ${plugin_target} TYPE)
    if(NOT _cv_plugin_type STREQUAL "MODULE_LIBRARY")
        return()
    endif()
    add_custom_command(TARGET editor POST_BUILD
            COMMAND ${CMAKE_COMMAND} -E make_directory "$<TARGET_FILE_DIR:editor>/${plugin_dir}"
            COMMAND ${CMAKE_COMMAND} -E copy_if_different
                    "$<TARGET_FILE:${plugin_target}>" "$<TARGET_FILE_DIR:editor>/${plugin_dir}/"
            COMMENT "Deploying Qt ${plugin_dir} plugin next to editor"
            VERBATIM)
endfunction()

if(WIN32)
    if(NOT TARGET Qt6::QWindowsIntegrationPlugin)
        # Without the platform plugin the editor cannot start at all.
        message(WARNING "Qt6::QWindowsIntegrationPlugin not found: the Qt platform plugin is not deployed next to "
                        "editor.exe. Set QT_QPA_PLATFORM_PLUGIN_PATH to "
                        "<vcpkg_installed>/<triplet>/Qt6/plugins/platforms (debug/Qt6/plugins/platforms for Debug).")
    endif()
    cv_deploy_qt_plugin(Qt6::QWindowsIntegrationPlugin platforms)
    cv_deploy_qt_plugin(Qt6::QModernWindowsStylePlugin styles)
endif()

# The TSan and coverage runs of the editor tests use Qt's offscreen platform (tests/cpp/CMakeLists.txt). A static Qt
# (vcpkg's default on Linux) only contains the platform plugins that are imported explicitly.
if((CV_SANITIZE MATCHES "thread" OR CV_COVERAGE) AND TARGET Qt6::QOffscreenIntegrationPlugin)
    get_target_property(_cv_offscreen_type Qt6::QOffscreenIntegrationPlugin TYPE)
    if(_cv_offscreen_type STREQUAL "STATIC_LIBRARY")
        qt_import_plugins(editor INCLUDE Qt6::QOffscreenIntegrationPlugin)
    endif()
    unset(_cv_offscreen_type)
endif()

# clang-cl (MSVC ABI) + lld-link: the manifest lld generates by itself contains a
# <requestedExecutionLevel> without its required `level` attribute, so Windows
# refuses to start editor.exe ("application could not be started because its
# side-by-side configuration is incorrect", error 14001; SideBySide event 62;
# ctest: "Process not started"). Link with /MANIFEST:NO instead and embed the
# manifest in editor.manifest, which CMake merges into the executable with mt.
# MSVC's link.exe writes a valid manifest, so that build is left alone.
if(WIN32 AND CMAKE_CXX_COMPILER_ID STREQUAL "Clang"
        AND CMAKE_CXX_COMPILER_FRONTEND_VARIANT STREQUAL "MSVC")
    target_sources(editor PRIVATE editor.manifest)
    target_link_options(editor PRIVATE /MANIFEST:NO)
endif()

if(APPLE)
    # The .mm file includes headers that use std::expected, so it needs
    # the same language level as the C++ sources.
    set_target_properties(editor PROPERTIES OBJCXX_STANDARD 23 OBJCXX_STANDARD_REQUIRED ON)
    target_link_libraries(editor PRIVATE "-framework AppKit" "-framework QuartzCore")
elseif(UNIX)
    target_link_libraries(editor PRIVATE X11)
endif()

# ffi.h/the Rust staticlib are reached through cv-ffi (see
# engine/cpp/ffi-cpp/CMakeLists.txt) -- the editor itself no longer talks
# to the raw C ABI directly, so no link_ffi(editor) call here.
