add_library(lrc_pipeline STATIC
  src/pipeline.c
  src/ffi.c
)
add_library(lrc::pipeline ALIAS lrc_pipeline)
target_include_directories(lrc_pipeline PUBLIC $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/include>)
target_link_libraries(lrc_pipeline PUBLIC lrc::providers)
vey_apply_c_flags(lrc_pipeline)

if(VEY_C_TESTS)
  add_executable(test_lrc_pipeline tests/test_pipeline.c)
  target_link_libraries(test_lrc_pipeline PRIVATE lrc_pipeline)
  add_test(NAME test_lrc_pipeline COMMAND test_lrc_pipeline)
endif()
