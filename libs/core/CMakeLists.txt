add_library(lrc_core STATIC src/core.c)
add_library(lrc::core ALIAS lrc_core)
target_include_directories(lrc_core PUBLIC $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/include>)
target_link_libraries(lrc_core PUBLIC lrc::formats lrc::validate)
vey_apply_c_flags(lrc_core)

if(VEY_C_TESTS)
  add_executable(test_lrc_core tests/test_core.c)
  target_link_libraries(test_lrc_core PRIVATE lrc_core)
  target_compile_definitions(test_lrc_core PRIVATE
    LRC_GOLDEN_DIR="C:/Users/superstilist/AppData/Local/Temp/opencode/lrc-golden"
  )
  add_test(NAME test_lrc_core COMMAND test_lrc_core)
endif()
