add_library(lrc_providers STATIC
  src/http_util.c
  src/prov_simple.c
  src/prov_unison.c
  src/prov_lrclib.c
  src/prov_binimum.c
  src/prov_ytmusic.c
  src/prov_kugou_qq.c
  src/prov_apple_deezer_az.c
)
add_library(lrc::providers ALIAS lrc_providers)
target_include_directories(lrc_providers PUBLIC $<BUILD_INTERFACE:${CMAKE_CURRENT_SOURCE_DIR}/include>)
target_link_libraries(lrc_providers PUBLIC lrc::core vey::fw_net)
vey_apply_c_flags(lrc_providers)

if(VEY_C_TESTS)
  add_executable(test_lrc_providers tests/test_providers.c)
  target_link_libraries(test_lrc_providers PRIVATE lrc_providers)
  add_test(NAME test_lrc_providers COMMAND test_lrc_providers)
endif()
