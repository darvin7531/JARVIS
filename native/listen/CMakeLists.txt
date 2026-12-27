cmake_minimum_required(VERSION 3.21)
project(jarvis_listen LANGUAGES C CXX)
find_package(OpenSSL 3 REQUIRED COMPONENTS Crypto)
find_package(nlohmann_json REQUIRED)
add_subdirectory("${DEPS}/stt" transcribe EXCLUDE_FROM_ALL)
# v0.6.0 uses CMAKE_SOURCE_DIR for the public header even as a subproject.
target_include_directories(transcribe PUBLIC "$<BUILD_INTERFACE:${DEPS}/stt/include>")

add_executable(jarvis-listen listen.cpp)
target_compile_features(jarvis-listen PRIVATE cxx_std_17)
target_include_directories(jarvis-listen SYSTEM PRIVATE "${DEPS}/ort/include")
target_link_libraries(jarvis-listen PRIVATE transcribe OpenSSL::Crypto nlohmann_json::nlohmann_json
    "${DEPS}/ort/lib/libonnxruntime.so")
set_target_properties(jarvis-listen PROPERTIES INSTALL_RPATH "$ORIGIN/../lib/jarvis-listen")
install(TARGETS jarvis-listen RUNTIME DESTINATION bin COMPONENT listener)
install(DIRECTORY "${DEPS}/ort/lib/" DESTINATION lib/jarvis-listen COMPONENT listener
    FILES_MATCHING PATTERN "libonnxruntime.so*")
install(FILES "${DEPS}/stt/LICENSE" "${DEPS}/stt/THIRD-PARTY-LICENSES.md"
    DESTINATION share/licenses/jarvis-listen/transcribe COMPONENT listener)
install(FILES "${DEPS}/ort/LICENSE" "${DEPS}/ort/ThirdPartyNotices.txt"
    DESTINATION share/licenses/jarvis-listen/onnxruntime COMPONENT listener)
