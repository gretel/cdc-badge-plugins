cmake_minimum_required(VERSION 3.19)
project(my_plugin C)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)

add_executable(my_plugin plugin.c)
target_include_directories(my_plugin PRIVATE ${CMAKE_SOURCE_DIR}/../)

# The exported API level is the host_api_level_min of the manifest.
set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS meta.json)
file(READ ${CMAKE_SOURCE_DIR}/meta.json MANIFEST)
string(JSON API_LEVEL GET "${MANIFEST}" host_api_level_min)
if(NOT API_LEVEL MATCHES "^([0-9]+)\\.([0-9]+)(\\.([0-9]+))?$")
    message(FATAL_ERROR "meta.json: host_api_level_min must be MAJOR.MINOR or MAJOR.MINOR.PATCH")
endif()
set(API_PATCH 0)
if(CMAKE_MATCH_4)
    set(API_PATCH ${CMAKE_MATCH_4})
endif()
target_compile_definitions(my_plugin PRIVATE
    PLUGIN_API_MAJOR=${CMAKE_MATCH_1}
    PLUGIN_API_MINOR=${CMAKE_MATCH_2}
    PLUGIN_API_PATCH=${API_PATCH}
)

# Expect a WASI-compatible clang toolchain:
#   cmake -B build -DCMAKE_TOOLCHAIN_FILE=path/to/wasi-sdk.cmake -G Ninja
#   cmake --build build
# The 32 KiB shadow stack plus the data must fit linear_memory_kb in meta.json
# (see docs/manifest_schema.md). Host functions stay undefined at link time:
# host_api.h marks them as imports of the WASM module "cdc".
target_link_options(my_plugin PRIVATE
    -Wl,--no-entry
    -Wl,--allow-undefined
    -Wl,--stack-first
    -Wl,-z,stack-size=32768
    -Wl,--export=plugin_required_api_major
    -Wl,--export=plugin_required_api_minor
    -Wl,--export=plugin_required_api_patch
    -Wl,--export=plugin_init
    -Wl,--export=plugin_deinit
    -Wl,--export=plugin_on_enter
    -Wl,--export=plugin_on_exit
    -nostdlib
)

set_target_properties(my_plugin PROPERTIES SUFFIX ".wasm")
