# Keep the vendored Dynarmic checkout untouched. Its ARM64 spin lock emits
# SEVL/WFE at runtime, which traps under Android's x86 native bridge.
function(pomehle_android_spin_lock)
    set_source_files_properties("${CMAKE_CURRENT_SOURCE_DIR}/src/dynarmic/common/spin_lock_arm64.cpp"
        TARGET_DIRECTORY dynarmic PROPERTIES HEADER_FILE_ONLY ON)
    target_sources(dynarmic PRIVATE "${CMAKE_CURRENT_FUNCTION_LIST_DIR}/android_spin_lock.cpp")
endfunction()
cmake_language(DEFER CALL pomehle_android_spin_lock)
