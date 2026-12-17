add_library(lrc_formats STATIC src/formats.c)
add_library(lrc::formats ALIAS lrc_formats)
target_include_directories(lrc_formats PUBLIC $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/include>)
target_link_libraries(lrc_formats PUBLIC lrc::ttml)
vey_apply_c_flags(lrc_formats)

if(VEY_C_TESTS)
  add_executable(test_lrc_formats tests/test_formats.c)
  target_link_libraries(test_lrc_formats PRIVATE lrc_formats)
  target_compile_definitions(test_lrc_formats PRIVATE
    LRC_FIXTURE_DIR="${CMAKE_CURRENT_SOURCE_DIR}/../../tests/fixtures"
  )
  add_test(NAME test_lrc_formats COMMAND test_lrc_formats)
endif()
