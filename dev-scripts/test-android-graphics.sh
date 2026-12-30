#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
# Run after an arm64 Android release build, from a host with the NDK and cargo-ndk.
set -euo pipefail
cd "$(dirname "$0")/.."
serial=${1:?usage: bash dev-scripts/test-android-graphics.sh ADB_SERIAL [ANDROID_LIB_TEST_BINARY]}
profile=${CARGO_TARGET_DIR:-target}/aarch64-linux-android/release
binary=${2:-}
if [[ -z "$binary" ]]; then
    # sdl2-sys copies to deps, which fresh Cargo layouts may not create.
    mkdir -p "$profile/deps"
    export CFLAGS_aarch64_linux_android="-D__ANDROID_UNAVAILABLE_SYMBOLS_ARE_WEAK__ ${CFLAGS_aarch64_linux_android:-}"
    binary=$(cargo ndk -t arm64-v8a -p 29 test --lib --no-run --release \
        --no-default-features --features android-runtime --message-format=json |
        python3 -c 'import json,sys
for line in sys.stdin:
    message = json.loads(line)
    if message.get("reason") == "compiler-message":
        print(message["message"]["rendered"], file=sys.stderr)
    if message.get("executable") and message["profile"]["test"]:
        print(message["executable"])')
fi
ndk=${ANDROID_NDK_HOME:-${ANDROID_NDK:-}}
# A clean cargo-ndk target may not yet have the copy made by APK packaging.
cxx="$profile/libc++_shared.so"
if [[ ! -f "$cxx" && -n "$ndk" ]]; then
    for lib in "$ndk"/toolchains/llvm/prebuilt/*/sysroot/usr/lib/aarch64-linux-android/libc++_shared.so; do
        if [[ -f "$lib" ]]; then cxx=$lib; break; fi
    done
fi
[[ -f "$binary" && -f "$profile/libSDL2.so" && -f "$cxx" ]] || {
    echo "Missing test executable or Android release libraries" >&2
    exit 1
}
# A disk-full build produced a valid ELF header with a zeroed PLT relocation
# table. Check it before deploying, even when using a prebuilt test binary.
for reader in "$ndk"/toolchains/llvm/prebuilt/*/bin/llvm-readelf; do
    [[ -x "$reader" ]] || continue
    if ! "$reader" -Wr "$binary" | awk '
        /^Relocation section/ { plt = ($0 ~ /[.]rela[.]plt/) }
        plt && /R_AARCH64_JUMP_SLOT/ { valid = 1 }
        plt && /R_AARCH64_NONE/ { invalid = 1 }
        END { exit (!valid || invalid) }'; then
        echo "Invalid Android test PLT relocations. Check free space and rebuild $binary" >&2
        exit 1
    fi
    break
done
device() { adb -s "$serial" "$@"; }
dir=$(device shell mktemp -d /data/local/tmp/pome-gpu.XXXXXX | tr -d '\r')
[[ "$dir" =~ ^/data/local/tmp/pome-gpu\.[[:alnum:]]{6}$ ]] || exit 1
cleanup() {
    if [[ -n ${trace_file:-} ]]; then rm -f "$trace_file"; fi
    device shell "cd '$dir' && rm -f pome-tests libSDL2.so libc++_shared.so sample32 sample64 PomeHLE_log.txt PomeHLE_log_previous.txt && rmdir '$dir'"
}
trace_file=""
trap cleanup EXIT
trace_file=$(mktemp "${TMPDIR:-/tmp}/pome-trace.XXXXXX")
device push "$binary" "$dir/pome-tests"
device push "$profile/libSDL2.so" "$cxx" "$dir/"
# libtest exits successfully even if a renamed filter matches no tests.
# Require both a non-empty successful run and evidence from the intended paths.
run_suite() {
    local command=$1
    shift
    device shell "cd '$dir' && export TMPDIR='$dir' LD_LIBRARY_PATH='$dir' && $command" 2>&1 |
        awk -v required="$*" '
            BEGIN { count = split(required, names, " ") }
            { print; for (i=1; i<=count; ++i) if (index($0,names[i])) seen[i]=1 }
            /^test result: ok[.] [1-9][0-9]* passed/ { passed=1 }
            END {
                for (i=1; i<=count; ++i) if (!seen[i]) {
                    print "Missing test evidence: " names[i] > "/dev/stderr"; exit 1
                }
                if (!passed) exit 1
            }'
}
device shell "cd '$dir' && chmod 700 pome-tests"
run_suite 'timeout 120 ./pome-tests --include-ignored --nocapture --test-threads=1 --skip bench_region_readback gpu_tests shader_reuse draw_range range_upload scan_index programmable_gles gles64:: frameworks::opengles:: gles::' \
    render_pass_attachment_actions readback_invalidation bench_readback_workloads fidelity_color fidelity_metal fidelity_gles_es1 fidelity_gles_ios fidelity_es1_extra fidelity_es2_extra fidelity_es3_context fidelity_es3_draw fidelity_es3_feedback fidelity_es3_uniforms fidelity_es3_msaa fidelity_es3_values fidelity_es3_compressed fidelity_es3_transfer fidelity_es3_layers es1_guest_transfer_bounds es1_guest_string_errors es1_headless_strings_keep_storage blit_to_volume_uses_guest_image_pitch \
    vulkan_indexed_instanced_readback gles_hardware_readback gles_client_vertex_readback gles_client_vertex_bounds index_range_respects_restart_and_unsigned_elements es1_pixel_readback bench_msl_reuse compressed_upload_maps_exactly_the_bound_range | tee "$trace_file"
# Detect lost or interleaved observations, even when all libtests passed.
python3 tests/metal_fidelity/compare.py --require-current "$trace_file" \
    --ios "${POMEHLE_IOS_TRACE:-tests/metal_fidelity/ios-27.3-a20-pro.txt}"
run_suite 'timeout 100 ./pome-tests --test-threads=1 abi:: cpu:: libc::math:: dyld:: mach_o:: mem:: window:: arm64_native:: dispatch_time_uses_relative' \
    test_arm_exclusive_access darwin_exponents_and_positive_difference ieee_remainder_and_quotient_bits fidelity_arm32_address_checks window::controller_input_tests::
# Each probe owns a native guest, so run in separate processes.
for probe in fidelity_math::fidelity_short_text fidelity_math::fidelity_math \
             fidelity_math::fidelity_arm64_ios fidelity_format::fidelity_arm64_format \
             fidelity_eagl::native_eagl_imports fidelity_eagl::native_eagl_present \
             fidelity_threads::native_eagl_threads fidelity_threads::native_eagl_worker_present \
             fidelity_threads::sharing::native_eagl_sharing fidelity_eagl::native_eagl_queries \
             fidelity_eagl::native_eagl_worker_cleanup \
             fidelity_instructions::fidelity_arm64_instructions; do
    run_suite "timeout 60 ./pome-tests --ignored --nocapture --test-threads=1 --exact arm64_session::$probe" "$probe" | tee -a "$trace_file"
done
python3 tests/metal_fidelity/compare.py --runtime --require-current --feedback-spec --binary-spec "$trace_file" \
    --ios "${POMEHLE_IOS_TRACE:-tests/metal_fidelity/ios-27.3-a20-pro.txt}"
run_suite 'timeout 90 ./pome-tests --test-threads=1 dyld64:: mach_o64:: mem64:: objc64:: audio::metadata_tests:: audio::sound_test:: ios_version:: arm64_session::symbol_index arm64_session::fidelity_math::rounding_modes_and_inexact arm64_session::darwin_format:: arm64_session::audio_session64:: arm64_msl::' \
    hle_index_resolves_constants_only_in_dispatch_patterns rounding_modes_and_inexact checked_buffer_respects_object_size numbered_arguments_read_only_referenced_slots foundation_unichars_across_guest_pages foundation_combines_only_adjacent_surrogates bytes_and_stars bounded_count_and_floats objc64::tests::

# Optional guest executable samples. Only map the Mach-O images, never launch an app.
sample_env=""
for bits in 32 64; do
    key="POMEHLE_ARM${bits}_SAMPLE"
    sample=${!key:-}
    if [[ -n "$sample" ]]; then
        [[ -f "$sample" ]] || { echo "Invalid $key" >&2; exit 1; }
        device push "$sample" "$dir/sample$bits"
        sample_env="$sample_env $key='$dir/sample$bits'"
        run_suite "$key='$dir/sample$bits' timeout 30 ./pome-tests --ignored --nocapture --test-threads=1 real_arm${bits}_sample" "real_arm${bits}_sample"
    fi
done

# Opt in to the larger readback and dispatch benchmarks on a physical device.
if [[ ${POMEHLE_BENCH:-0} == 1 ]]; then
    run_suite "$sample_env timeout 180 ./pome-tests --ignored --nocapture --test-threads=1 bench_host_exports bench_region_readback bench_objc_dispatch bench_xml_walk" \
        "REGION_READBACK" "OBJC case=mixed_1024" "XML walk nodes=1024" "HOST_EXPORTS case=catalog"
fi
