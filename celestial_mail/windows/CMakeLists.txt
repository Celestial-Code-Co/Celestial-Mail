# Project-level configuration.
cmake_minimum_required(VERSION 3.14)
project(celestial_mail LANGUAGES CXX)

# The name of the executable created for the application. Change this to change
# the on-disk name of your application.
set(BINARY_NAME "celestial_mail")

# Explicitly opt in to modern CMake behaviors to avoid warnings with recent
# versions of CMake.
cmake_policy(VERSION 3.14...3.25)

# Define build configuration option.
get_property(IS_MULTICONFIG GLOBAL PROPERTY GENERATOR_IS_MULTI_CONFIG)
if(IS_MULTICONFIG)
  set(CMAKE_CONFIGURATION_TYPES "Debug;Profile;Release"
    CACHE STRING "" FORCE)
else()
  if(NOT CMAKE_BUILD_TYPE AND NOT CMAKE_CONFIGURATION_TYPES)
    set(CMAKE_BUILD_TYPE "Debug" CACHE
      STRING "Flutter build mode" FORCE)
    set_property(CACHE CMAKE_BUILD_TYPE PROPERTY STRINGS
      "Debug" "Profile" "Release")
  endif()
endif()
# Define settings for the Profile build mode.
set(CMAKE_EXE_LINKER_FLAGS_PROFILE "${CMAKE_EXE_LINKER_FLAGS_RELEASE}")
set(CMAKE_SHARED_LINKER_FLAGS_PROFILE "${CMAKE_SHARED_LINKER_FLAGS_RELEASE}")
set(CMAKE_C_FLAGS_PROFILE "${CMAKE_C_FLAGS_RELEASE}")
set(CMAKE_CXX_FLAGS_PROFILE "${CMAKE_CXX_FLAGS_RELEASE}")

# Use Unicode for all projects.
add_definitions(-DUNICODE -D_UNICODE)

# Compilation settings that should be applied to most targets.
#
# Be cautious about adding new options here, as plugins use this function by
# default. In most cases, you should add new options to specific targets instead
# of modifying this function.
function(APPLY_STANDARD_SETTINGS TARGET)
  target_compile_features(${TARGET} PUBLIC cxx_std_17)
  target_compile_options(${TARGET} PRIVATE /W4 /WX /wd4100)
  target_compile_options(${TARGET} PRIVATE /EHsc)
  target_compile_definitions(${TARGET} PRIVATE "_HAS_EXCEPTIONS=0")
  target_compile_definitions(${TARGET} PRIVATE "$<$<CONFIG:Debug>:_DEBUG>")
endfunction()

# Flutter library and tool build rules.
set(FLUTTER_MANAGED_DIR "${CMAKE_CURRENT_SOURCE_DIR}/flutter")
add_subdirectory(${FLUTTER_MANAGED_DIR})

# Application build; see runner/CMakeLists.txt.
add_subdirectory("runner")


# Generated plugin build rules, which manage building the plugins and adding
# them to the application.
include(flutter/generated_plugins.cmake)


# === Installation ===
# Support files are copied into place next to the executable, so that it can
# run in place. This is done instead of making a separate bundle (as on Linux)
# so that building and running from within Visual Studio will work.
set(BUILD_BUNDLE_DIR "$<TARGET_FILE_DIR:${BINARY_NAME}>")
# Make the "install" step default, as it's required to run.
set(CMAKE_VS_INCLUDE_INSTALL_TO_DEFAULT_BUILD 1)
if(CMAKE_INSTALL_PREFIX_INITIALIZED_TO_DEFAULT)
  set(CMAKE_INSTALL_PREFIX "${BUILD_BUNDLE_DIR}" CACHE PATH "..." FORCE)
endif()

set(INSTALL_BUNDLE_DATA_DIR "${CMAKE_INSTALL_PREFIX}/data")
set(INSTALL_BUNDLE_LIB_DIR "${CMAKE_INSTALL_PREFIX}")

install(TARGETS ${BINARY_NAME} RUNTIME DESTINATION "${CMAKE_INSTALL_PREFIX}"
  COMPONENT Runtime)

install(FILES "${FLUTTER_ICU_DATA_FILE}" DESTINATION "${INSTALL_BUNDLE_DATA_DIR}"
  COMPONENT Runtime)

install(FILES "${FLUTTER_LIBRARY}" DESTINATION "${INSTALL_BUNDLE_LIB_DIR}"
  COMPONENT Runtime)

if(PLUGIN_BUNDLED_LIBRARIES)
  install(FILES "${PLUGIN_BUNDLED_LIBRARIES}"
    DESTINATION "${INSTALL_BUNDLE_LIB_DIR}"
    COMPONENT Runtime)
endif()

# Copy the native assets provided by the hook/build.dart from all packages.
set(NATIVE_ASSETS_DIR "${PROJECT_BUILD_DIR}native_assets/windows/")
install(DIRECTORY "${NATIVE_ASSETS_DIR}"
   DESTINATION "${INSTALL_BUNDLE_LIB_DIR}"
   COMPONENT Runtime)

# Bundle the Rust mail engine DLL alongside the executable when built.
set(RUST_ENGINE_RELEASE_DLL "${CMAKE_CURRENT_SOURCE_DIR}/../../rust/target/release/celestial_mail_engine.dll")
set(RUST_ENGINE_DEBUG_DLL "${CMAKE_CURRENT_SOURCE_DIR}/../../rust/target/debug/celestial_mail_engine.dll")
if(EXISTS "${RUST_ENGINE_RELEASE_DLL}")
  install(FILES "${RUST_ENGINE_RELEASE_DLL}" DESTINATION "${INSTALL_BUNDLE_LIB_DIR}" CONFIGURATIONS Release;Profile COMPONENT Runtime)
else()
  install(CODE "
    string(TOLOWER \"\${CMAKE_INSTALL_CONFIG_NAME}\" _celestial_dll_cfg)
    if(_celestial_dll_cfg STREQUAL \"release\" OR _celestial_dll_cfg STREQUAL \"profile\")
      message(FATAL_ERROR \"Missing release Rust engine DLL: ${RUST_ENGINE_RELEASE_DLL}\")
    endif()
  " COMPONENT Runtime)
endif()
if(EXISTS "${RUST_ENGINE_DEBUG_DLL}")
  install(FILES "${RUST_ENGINE_DEBUG_DLL}" DESTINATION "${INSTALL_BUNDLE_LIB_DIR}" CONFIGURATIONS Debug COMPONENT Runtime)
endif()

# Fully re-copy the assets directory on each build to avoid having stale files
# from a previous install.
set(FLUTTER_ASSET_DIR_NAME "flutter_assets")
install(CODE "
  file(REMOVE_RECURSE \"${INSTALL_BUNDLE_DATA_DIR}/${FLUTTER_ASSET_DIR_NAME}\")
  " COMPONENT Runtime)
install(DIRECTORY "${PROJECT_BUILD_DIR}/${FLUTTER_ASSET_DIR_NAME}"
  DESTINATION "${INSTALL_BUNDLE_DATA_DIR}" COMPONENT Runtime)

# Install the AOT library on non-Debug builds only.
install(FILES "${AOT_LIBRARY}" DESTINATION "${INSTALL_BUNDLE_DATA_DIR}"
  CONFIGURATIONS Profile;Release
  COMPONENT Runtime)

# Bundle the required Visual C++ runtime DLLs app-local so clean Windows PCs
# and non-admin per-user installs launch without a separate redistributable.
set(CMAKE_INSTALL_SYSTEM_RUNTIME_LIBS_SKIP TRUE)
set(CMAKE_INSTALL_UCRT_LIBRARIES FALSE)
set(CMAKE_INSTALL_DEBUG_LIBRARIES FALSE)
set(CMAKE_INSTALL_DEBUG_LIBRARIES_ONLY FALSE)
include(InstallRequiredSystemLibraries)
set(_CELESTIAL_REQUIRED_CRT_NAMES
  "vcruntime140.dll"
  "vcruntime140_1.dll"
  "msvcp140.dll"
)
set(_CELESTIAL_REQUIRED_CRT_LIBS)
set(_CELESTIAL_FOUND_CRT_NAMES)
foreach(_crt_lib IN LISTS CMAKE_INSTALL_SYSTEM_RUNTIME_LIBS)
  get_filename_component(_crt_name "${_crt_lib}" NAME)
  string(TOLOWER "${_crt_name}" _crt_name_lower)
  list(FIND _CELESTIAL_REQUIRED_CRT_NAMES "${_crt_name_lower}" _crt_req_idx)
  list(FIND _CELESTIAL_FOUND_CRT_NAMES "${_crt_name_lower}" _crt_dup_idx)
  if(NOT _crt_req_idx EQUAL -1 AND _crt_dup_idx EQUAL -1)
    if(EXISTS "${_crt_lib}" AND NOT IS_DIRECTORY "${_crt_lib}")
      list(APPEND _CELESTIAL_REQUIRED_CRT_LIBS "${_crt_lib}")
      list(APPEND _CELESTIAL_FOUND_CRT_NAMES "${_crt_name_lower}")
    endif()
  endif()
endforeach()
set(_CELESTIAL_MISSING_CRT_NAMES)
foreach(_req_crt_name IN LISTS _CELESTIAL_REQUIRED_CRT_NAMES)
  list(FIND _CELESTIAL_FOUND_CRT_NAMES "${_req_crt_name}" _crt_found_idx)
  if(_crt_found_idx EQUAL -1)
    list(APPEND _CELESTIAL_MISSING_CRT_NAMES "${_req_crt_name}")
  endif()
endforeach()
if(_CELESTIAL_REQUIRED_CRT_LIBS)
  install(FILES ${_CELESTIAL_REQUIRED_CRT_LIBS}
    DESTINATION "${INSTALL_BUNDLE_LIB_DIR}"
    CONFIGURATIONS Release;Profile
    COMPONENT Runtime)
endif()
if(_CELESTIAL_MISSING_CRT_NAMES)
  string(JOIN ", " _missing_crt_str ${_CELESTIAL_MISSING_CRT_NAMES})
  set(_missing_crt_msg
    "Missing required MSVC runtime DLL(s) for app-local bundling via InstallRequiredSystemLibraries: ${_missing_crt_str}")
  if(IS_MULTICONFIG)
    # Fail Release/Profile install packaging while allowing Debug-only builds to configure.
    install(CODE "
      string(TOLOWER \"\${CMAKE_INSTALL_CONFIG_NAME}\" _celestial_cfg_lower)
      if(_celestial_cfg_lower STREQUAL \"release\" OR _celestial_cfg_lower STREQUAL \"profile\")
        message(FATAL_ERROR \"${_missing_crt_msg}\")
      endif()
    " COMPONENT Runtime)
    message(WARNING "${_missing_crt_msg}")
  elseif(CMAKE_BUILD_TYPE MATCHES "^(Release|Profile)$")
    message(FATAL_ERROR "${_missing_crt_msg}")
  else()
    message(WARNING "${_missing_crt_msg}")
  endif()
endif()
