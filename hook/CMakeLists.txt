cmake_minimum_required(VERSION 3.22)
project(picoet_hook C CXX ASM)

# ---- ShadowHook 2.0.1 (Git submodule: WolalaQAQ/shadowhook-static) ----------
# Built as an OBJECT library (not an archive) on purpose: ShadowHook's errno
# module is initialised in its own `__attribute__((constructor))` and our
# constructor calls shadowhook_init(). Listing the ShadowHook objects before
# ours makes sh_errno_ctor enter .init_array first, so the TLS errno key exists
# by the time we init. (Verified offline from .init_array order.)
set(SH_ROOT "${CMAKE_CURRENT_SOURCE_DIR}/third_party/shadowhook")
if(NOT EXISTS "${SH_ROOT}/CMakeLists.txt")
    message(FATAL_ERROR
        "ShadowHook submodule not found at '${SH_ROOT}'. "
        "Run 'git submodule update --init hook/third_party/shadowhook'.")
endif()
set(SHADOWHOOK_STATIC_NO_LINKER_MONITOR ON CACHE BOOL "" FORCE)
set(SHADOWHOOK_STATIC_NO_ELF_GAP ON CACHE BOOL "" FORCE)
set(SHADOWHOOK_STATIC_SCAN_MAPS_FOR_ISLAND ON CACHE BOOL "" FORCE)
set(SHADOWHOOK_STATIC_HIDDEN_VISIBILITY ON CACHE BOOL "" FORCE)
set(SHADOWHOOK_STATIC_OPT_FLAG "-Os" CACHE STRING "" FORCE)
add_subdirectory("${SH_ROOT}" "${CMAKE_CURRENT_BINARY_DIR}/shadowhook" EXCLUDE_FROM_ALL)

# ---- our payload object (placed after ShadowHook for ctor ordering) ---------
# Compiled as C++17: the high-rate path reuses the verified source-dt and
# effective-observation-time code and needs exceptions. -fno-omit-frame-pointer is
# required because merge_proxy reads its caller via __builtin_return_address;
# -ffp-contract=off keeps the reconstructed stock arithmetic exact.
set_source_files_properties(src/picoet_hook.c PROPERTIES LANGUAGE CXX)
add_library(picoet_obj OBJECT
    src/picoet_hook.c
    src/expression/high_rate.cpp
    src/expression/integration.cpp
    src/expression/mouth.cpp
    src/expression/numerical.cpp
    src/expression/postprocessing.cpp
    src/expression/postprocessing_file.cpp
    src/expression/state.cpp)
set_target_properties(picoet_obj PROPERTIES POSITION_INDEPENDENT_CODE ON)
target_compile_options(picoet_obj PRIVATE
    -std=c++17 -O2 -fPIC -fexceptions -fvisibility=hidden -Wall -Wextra
    -fno-omit-frame-pointer -ffp-contract=off)
target_include_directories(picoet_obj PRIVATE $<TARGET_PROPERTY:shadowhook::obj,INTERFACE_INCLUDE_DIRECTORIES>)

add_library(picoet_hook SHARED
    $<TARGET_OBJECTS:shadowhook_obj>
    $<TARGET_OBJECTS:picoet_obj>)
set_target_properties(picoet_hook PROPERTIES OUTPUT_NAME picoet_hook PREFIX "lib")
target_link_options(picoet_hook PRIVATE
    "-Wl,-soname,libpicoet_hook.so"
    "-Wl,--gc-sections"
    "-Wl,-z,max-page-size=16384"
    "-static-libstdc++"
    "-Wl,--exclude-libs,ALL")
target_link_libraries(picoet_hook PRIVATE log dl m)

# ---- injector + benign control target --------------------------------------
add_executable(picoet-inject src/picoet-inject.c)
target_compile_options(picoet-inject PRIVATE -O2 -fPIE -Wall -Wextra)
target_link_libraries(picoet-inject PRIVATE dl)

add_executable(picoet-target src/picoet-target.c)
target_compile_options(picoet-target PRIVATE -O2 -fPIE -Wall -Wextra)
target_link_libraries(picoet-target PRIVATE dl)

add_executable(picoet-config src/picoet-config.cpp src/expression/postprocessing.cpp
    src/expression/postprocessing_file.cpp src/runtime_settings_file.cpp)
target_compile_options(picoet-config PRIVATE -std=c++17 -O2 -fPIE -Wall -Wextra)
target_link_options(picoet-config PRIVATE -static-libstdc++)

add_executable(picoet-panel src/picoet-panel.cpp)
target_compile_features(picoet-panel PRIVATE cxx_std_17)
target_compile_options(picoet-panel PRIVATE -O2 -fPIE -Wall -Wextra -Werror)
target_link_options(picoet-panel PRIVATE -static-libstdc++)

option(PICOET_BUILD_PROCESSING_TESTS "Build isolated postprocessing tests" OFF)
if(PICOET_BUILD_PROCESSING_TESTS)
    add_subdirectory(tests)
endif()
