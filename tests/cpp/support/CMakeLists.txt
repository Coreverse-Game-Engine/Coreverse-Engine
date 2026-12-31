# Shared code of the GTest-based C++ tests.
add_library(cv_test_support INTERFACE)
add_library(cv_test::support ALIAS cv_test_support)
target_include_directories(cv_test_support INTERFACE ${CMAKE_CURRENT_SOURCE_DIR}/include)

if(TARGET editor_project)
    find_package(Qt6 REQUIRED COMPONENTS Core)
    add_library(cv_test_qt_core_main STATIC QtCoreMain.cpp)
    add_library(cv_test::qt_core_main ALIAS cv_test_qt_core_main)
    target_link_libraries(cv_test_qt_core_main
            PUBLIC GTest::gtest Qt6::Core cv_test::support
            PRIVATE compiler_warnings)
endif()
