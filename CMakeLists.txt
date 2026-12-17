cmake_minimum_required(VERSION 3.20)
project(vey_lrc_c VERSION 0.5.0 LANGUAGES C)

# Allow standalone builds from vey-lrc/ OR inclusion from c/CMakeLists.txt
if(NOT TARGET vey::fw_core)
  set(VEY_C_DIR "${CMAKE_CURRENT_SOURCE_DIR}/.." CACHE PATH "Path to the C workspace root")
  set(VEY_C_STANDALONE_SUBPROJECT "vey-lrc" CACHE STRING "" FORCE)
  add_subdirectory("${VEY_C_DIR}" vey_c_build)
endif()

add_subdirectory(libs/model)
add_subdirectory(libs/ttml)
add_subdirectory(libs/formats)
add_subdirectory(libs/validate)
add_subdirectory(libs/core)
add_subdirectory(libs/providers)
add_subdirectory(libs/pipeline)
