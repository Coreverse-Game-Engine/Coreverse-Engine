# cmake/VulkanValidationLayer.cmake
# Makes the GPU tests find VK_LAYER_KHRONOS_validation and keeps the OBS capture
# layer out of them.
#
#   cv_vulkan_test_environment(<out-var>)
#       Sets <out-var> to a list of "NAME=value" entries for the ENVIRONMENT
#       property of a gpu test:
#         VK_ADD_LAYER_PATH=<dir>            the vcpkg-installed validation layer
#                                            (only when its manifest is found)
#         DISABLE_VULKAN_OBS_CAPTURE=1       disables OBS's implicit Vulkan layer
#
# Why:
#   * The "vulkan-validation" vcpkg feature installs the layer into the vcpkg
#     tree, which the Vulkan loader does not search on Windows (it only knows
#     the registry / system paths). Without VK_ADD_LAYER_PATH the loader never
#     lists VK_LAYER_KHRONOS_validation, the renderer silently runs without it
#     and CV_REQUIRE_VALIDATION=1 fails ("... the validation layer is not
#     running").
#   * OBS Studio installs an implicit layer (graphics-hook) that is loaded into
#     every Vulkan process ("[OBS] graphics-hook.dll loaded against process").
#     Hooking vkCreateSwapchainKHR / vkQueuePresentKHR inside a debugged process
#     made lldb-server crash (0xC0000005) in every test that creates a swapchain.
#     OBS documents DISABLE_VULKAN_OBS_CAPTURE for turning it off.

function(cv_vulkan_test_environment out_var)
    set(_env "DISABLE_VULKAN_OBS_CAPTURE=1")

    set(_roots)
    if(DEFINED VCPKG_INSTALLED_DIR AND DEFINED VCPKG_TARGET_TRIPLET)
        list(APPEND _roots "${VCPKG_INSTALLED_DIR}/${VCPKG_TARGET_TRIPLET}")
    endif()
    if(DEFINED _VCPKG_INSTALLED_DIR AND DEFINED VCPKG_TARGET_TRIPLET)
        list(APPEND _roots "${_VCPKG_INSTALLED_DIR}/${VCPKG_TARGET_TRIPLET}")
    endif()
    list(REMOVE_DUPLICATES _roots)

    # Only Windows needs this (the Linux CI uses the distribution's layer, which the
    # loader finds on its own, and must keep behaving exactly as before).
    set(_layer_dir "")
    if(NOT WIN32)
        set(_roots)
    endif()
    foreach(_root IN LISTS _roots)
        # The release layer first; the debug one is only a fallback.
        foreach(_suffix
                bin share/vulkan/explicit_layer.d etc/vulkan/explicit_layer.d lib
                debug/bin debug/share/vulkan/explicit_layer.d debug/lib)
            if(NOT _layer_dir AND EXISTS "${_root}/${_suffix}/VkLayer_khronos_validation.json")
                set(_layer_dir "${_root}/${_suffix}")
            endif()
        endforeach()
    endforeach()

    # Not in any of the usual places: look through the trees that can hold a layer manifest.
    if(NOT _layer_dir)
        foreach(_root IN LISTS _roots)
            foreach(_sub bin share etc lib)
                if(NOT _layer_dir)
                    file(GLOB_RECURSE _hits "${_root}/${_sub}/*VkLayer_khronos_validation.json")
                    if(_hits)
                        list(GET _hits 0 _first_hit)
                        get_filename_component(_layer_dir "${_first_hit}" DIRECTORY)
                    endif()
                endif()
            endforeach()
        endforeach()
    endif()

    if(_layer_dir)
        file(TO_NATIVE_PATH "${_layer_dir}" _layer_dir_native)
        list(APPEND _env "VK_ADD_LAYER_PATH=${_layer_dir_native}")
        message(STATUS "Coreverse: Vulkan validation layer for the tests: ${_layer_dir}")
    elseif(WIN32 AND (RENDERER_FORCE_VALIDATION OR CMAKE_BUILD_TYPE STREQUAL "Debug"))
        message(WARNING
                "Coreverse: VkLayer_khronos_validation.json was not found in the vcpkg tree "
                "(${_roots}). The GPU tests only get validation when the layer is installed "
                "system-wide (Vulkan SDK). Configure with -DVCPKG_MANIFEST_FEATURES=vulkan-validation.")
    endif()

    set(${out_var} "${_env}" PARENT_SCOPE)
endfunction()
