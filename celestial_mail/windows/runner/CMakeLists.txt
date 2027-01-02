cmake_minimum_required(VERSION 3.14)
project(runner LANGUAGES CXX)

# Define the application target. To change its name, change BINARY_NAME in the
# top-level CMakeLists.txt, not the value here, or `flutter run` will no longer
# work.
#
# Any new source files that you add to the application should be added here.
add_executable(${BINARY_NAME} WIN32
  "flutter_window.cpp"
  "main.cpp"
  "utils.cpp"
  "win32_window.cpp"
  "${FLUTTER_MANAGED_DIR}/generated_plugin_registrant.cc"
  "Runner.rc"
  "runner.exe.manifest"
)

# Keep the bundled native DLL in lockstep with the Rust ABI. Building both
# profiles prevents an older configuration-specific DLL from being recopied.
find_program(CARGO_EXECUTABLE cargo)
if(NOT CARGO_EXECUTABLE)
  message(FATAL_ERROR "Rust Cargo is required to build the CELESTIAL Mail engine")
endif()
set(_RUST_ROOT "${CMAKE_CURRENT_SOURCE_DIR}/../../../rust")
set(_RUST_MANIFEST "${_RUST_ROOT}/Cargo.toml")
set(_RUST_TARGET_DIR "${_RUST_ROOT}/target")
add_custom_target(build_celestial_mail_engine
  COMMAND "${CARGO_EXECUTABLE}" build --manifest-path "${_RUST_MANIFEST}" --lib
  COMMAND "${CARGO_EXECUTABLE}" build --manifest-path "${_RUST_MANIFEST}" --release --lib
  WORKING_DIRECTORY "${_RUST_ROOT}"
  BYPRODUCTS
    "${_RUST_TARGET_DIR}/debug/celestial_mail_engine.dll"
    "${_RUST_TARGET_DIR}/release/celestial_mail_engine.dll"
  VERBATIM
)
add_dependencies(${BINARY_NAME} build_celestial_mail_engine)

# Apply the standard set of build settings. This can be removed for applications
# that need different build settings.
apply_standard_settings(${BINARY_NAME})

# Add preprocessor definitions for the build version.
target_compile_definitions(${BINARY_NAME} PRIVATE "FLUTTER_VERSION=\"${FLUTTER_VERSION}\"")
target_compile_definitions(${BINARY_NAME} PRIVATE "FLUTTER_VERSION_MAJOR=${FLUTTER_VERSION_MAJOR}")
target_compile_definitions(${BINARY_NAME} PRIVATE "FLUTTER_VERSION_MINOR=${FLUTTER_VERSION_MINOR}")
target_compile_definitions(${BINARY_NAME} PRIVATE "FLUTTER_VERSION_PATCH=${FLUTTER_VERSION_PATCH}")
target_compile_definitions(${BINARY_NAME} PRIVATE "FLUTTER_VERSION_BUILD=${FLUTTER_VERSION_BUILD}")

# Disable Windows macros that collide with C++ standard library functions.
target_compile_definitions(${BINARY_NAME} PRIVATE "NOMINMAX")

# Add dependency libraries and include directories. Add any application-specific
# dependencies here.
target_link_libraries(${BINARY_NAME} PRIVATE flutter flutter_wrapper_app)
target_link_libraries(${BINARY_NAME} PRIVATE "dwmapi.lib")
target_include_directories(${BINARY_NAME} PRIVATE "${CMAKE_SOURCE_DIR}")

# Run the Flutter tool portions of the build. This must not be removed.
add_dependencies(${BINARY_NAME} flutter_assemble)

# Automatically copy celestial_mail_engine.dll matching the active build configuration
set(_RUST_DEBUG_DLL "${_RUST_TARGET_DIR}/debug/celestial_mail_engine.dll")
set(_RUST_RELEASE_DLL "${_RUST_TARGET_DIR}/release/celestial_mail_engine.dll")
add_custom_command(
  TARGET ${BINARY_NAME} POST_BUILD
  COMMAND ${CMAKE_COMMAND} -E copy_if_different
    "$<IF:$<OR:$<CONFIG:Release>,$<CONFIG:Profile>>,${_RUST_RELEASE_DLL},${_RUST_DEBUG_DLL}>"
    "$<TARGET_FILE_DIR:${BINARY_NAME}>"
  COMMENT "Copying configuration-matched native Rust mail engine DLL to runner directory"
)
