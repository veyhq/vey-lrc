add_library(lrc_validate STATIC src/validate.c)
add_library(lrc::validate ALIAS lrc_validate)
target_include_directories(lrc_validate PUBLIC $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/include>)
target_link_libraries(lrc_validate PUBLIC vey::fw_core)
vey_apply_c_flags(lrc_validate)

if(VEY_C_TESTS)
  add_executable(test_lrc_validate tests/test_validate.c)
  target_link_libraries(test_lrc_validate PRIVATE lrc_validate)
  target_compile_definitions(test_lrc_validate PRIVATE
    LRC_GOLDEN_DIR="C:/Users/superstilist/AppData/Local/Temp/opencode/lrc-golden"
  )
  add_test(NAME test_lrc_validate COMMAND test_lrc_validate)
endif()
