#!/usr/bin/env bash
# Stage all five Android PIE sidecar executables for arm64-v8a and x86_64 into
# android/app/src/main/jniLibs/<abi>/lib*.so.
#
# Local Rust binaries (collie-pack-headless and pack-tunnel) are cross-compiled
# from ../desktop with 16 KB ELF LOAD alignment. External sidecars (colliesocket,
# collie-whistle, cloudflared) can be supplied via PREBUILT_* env vars or
# default local paths.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
DESKTOP_DIR="${REPO_ROOT}/desktop"
JNILIBS_DIR="${SCRIPT_DIR}/app/src/main/jniLibs"

ANDROID_API="${ANDROID_API:-29}"
NDK_VERSION="${NDK_VERSION:-28.0.13004108}"
ANDROID_SDK_ROOT_RESOLVED="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-$HOME/Android/Sdk}}"
if [[ ! -d "${ANDROID_SDK_ROOT_RESOLVED}/ndk/${NDK_VERSION}" && -d "/var/home/x/Android/Sdk/ndk/${NDK_VERSION}" ]]; then
    ANDROID_SDK_ROOT_RESOLVED="/var/home/x/Android/Sdk"
fi
ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-${ANDROID_SDK_ROOT_RESOLVED}/ndk/${NDK_VERSION}}"
NDK_TOOLCHAIN="${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/linux-x86_64/bin"

export PATH="${HOME}/.cargo/bin:${PATH}"
export RUSTC_WRAPPER=""
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-${HOME}/.cache/collie-pack-cargo-target}"

mkdir -p "${JNILIBS_DIR}/arm64-v8a" "${JNILIBS_DIR}/x86_64"

stage_binary() {
    local src="$1"
    local dst="$2"
    if [[ ! -f "${src}" ]]; then
        echo "ERROR: missing sidecar binary: ${src}" >&2
        exit 1
    fi
    install -m 0755 "${src}" "${dst}"
    echo "Staged $(basename "${dst}") ($(stat -c%s "${dst}") bytes) -> ${dst}"
}

build_rust_target() {
    local rust_target="$1"
    local clang_prefix="$2"
    local abi="$3"
    local linker="${NDK_TOOLCHAIN}/${clang_prefix}${ANDROID_API}-clang"
    local ar="${NDK_TOOLCHAIN}/llvm-ar"
    if [[ ! -x "${linker}" ]]; then
        echo "ERROR: NDK linker not found at ${linker}" >&2
        echo "Set ANDROID_NDK_HOME or install NDK ${NDK_VERSION}." >&2
        exit 1
    fi

    local target_upper
    target_upper="$(echo "${rust_target}" | tr '[:lower:]-' '[:upper:]_')"

    echo "=== Building pack-core (collie-pack-headless) and pack-tunnel for ${rust_target} (${abi}) ==="
    (
        cd "${DESKTOP_DIR}"
        env \
            "CARGO_TARGET_${target_upper}_LINKER=${linker}" \
            "CC_${rust_target//-/_}=${linker}" \
            "AR_${rust_target//-/_}=${ar}" \
            "CARGO_TARGET_${target_upper}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384" \
            cargo build --locked --release --target "${rust_target}" \
                -p pack-core --no-default-features --features headless --bin collie-pack-headless
        env \
            "CARGO_TARGET_${target_upper}_LINKER=${linker}" \
            "CC_${rust_target//-/_}=${linker}" \
            "AR_${rust_target//-/_}=${ar}" \
            "CARGO_TARGET_${target_upper}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384" \
            cargo build --locked --release --target "${rust_target}" \
                -p pack-tunnel --bin pack-tunnel
    )

    stage_binary \
        "${CARGO_TARGET_DIR}/${rust_target}/release/collie-pack-headless" \
        "${JNILIBS_DIR}/${abi}/libcollie_pack_headless.so"
    stage_binary \
        "${CARGO_TARGET_DIR}/${rust_target}/release/pack-tunnel" \
        "${JNILIBS_DIR}/${abi}/libpack_tunnel.so"
}

if [[ -n "${PREBUILT_PACK_HEADLESS_ARM64:-}" && -n "${PREBUILT_PACK_TUNNEL_ARM64:-}" ]]; then
    stage_binary "${PREBUILT_PACK_HEADLESS_ARM64}" "${JNILIBS_DIR}/arm64-v8a/libcollie_pack_headless.so"
    stage_binary "${PREBUILT_PACK_TUNNEL_ARM64}" "${JNILIBS_DIR}/arm64-v8a/libpack_tunnel.so"
else
    build_rust_target "aarch64-linux-android" "aarch64-linux-android" "arm64-v8a"
fi

if [[ -n "${PREBUILT_PACK_HEADLESS_X86_64:-}" && -n "${PREBUILT_PACK_TUNNEL_X86_64:-}" ]]; then
    stage_binary "${PREBUILT_PACK_HEADLESS_X86_64}" "${JNILIBS_DIR}/x86_64/libcollie_pack_headless.so"
    stage_binary "${PREBUILT_PACK_TUNNEL_X86_64}" "${JNILIBS_DIR}/x86_64/libpack_tunnel.so"
else
    build_rust_target "x86_64-linux-android" "x86_64-linux-android" "x86_64"
fi

SCRATCH_ROOT="${HOME}/agent-scratch/collie-pack"

MOLLYSOCKET_ARM64="${PREBUILT_MOLLYSOCKET_ARM64:-${SCRATCH_ROOT}/wt-colliesocket-android-out/bin/mollysocket-aarch64-linux-android}"
MOLLYSOCKET_X86_64="${PREBUILT_MOLLYSOCKET_X86_64:-${SCRATCH_ROOT}/wt-colliesocket-android-out/bin/mollysocket-x86_64-linux-android}"
WHISTLE_ARM64="${PREBUILT_WHISTLE_ARM64:-${SCRATCH_ROOT}/android-bins/libcollie_whistle-arm64-v8a.so}"
WHISTLE_X86_64="${PREBUILT_WHISTLE_X86_64:-${SCRATCH_ROOT}/android-bins/libcollie_whistle-x86_64.so}"
CLOUDFLARED_ARM64="${PREBUILT_CLOUDFLARED_ARM64:-${SCRATCH_ROOT}/lane4-spike/out/arm64/libcloudflared.so}"
CLOUDFLARED_X86_64="${PREBUILT_CLOUDFLARED_X86_64:-${SCRATCH_ROOT}/lane4-spike/out/amd64/libcloudflared.so}"

stage_binary "${MOLLYSOCKET_ARM64}" "${JNILIBS_DIR}/arm64-v8a/libcolliesocket.so"
stage_binary "${MOLLYSOCKET_X86_64}" "${JNILIBS_DIR}/x86_64/libcolliesocket.so"
stage_binary "${WHISTLE_ARM64}" "${JNILIBS_DIR}/arm64-v8a/libcollie_whistle.so"
stage_binary "${WHISTLE_X86_64}" "${JNILIBS_DIR}/x86_64/libcollie_whistle.so"
stage_binary "${CLOUDFLARED_ARM64}" "${JNILIBS_DIR}/arm64-v8a/libcloudflared.so"
stage_binary "${CLOUDFLARED_X86_64}" "${JNILIBS_DIR}/x86_64/libcloudflared.so"

echo "=== Staged jniLibs summary ==="
ls -lh "${JNILIBS_DIR}/arm64-v8a" "${JNILIBS_DIR}/x86_64"
