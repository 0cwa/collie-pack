#!/usr/bin/env bash
# Stage all five Android PIE sidecar executables for arm64-v8a and x86_64 into
# android/app/src/main/jniLibs/<abi>/lib*.so with verified 16 KB ELF alignment.
#
# Pinned external sidecars are built from source when PREBUILT_* overrides are
# not provided. Local checkouts under $HOME/Dev/* are used if present; otherwise
# pinned commits are fetched into a temporary scratch directory.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
DESKTOP_DIR="${REPO_ROOT}/desktop"
JNILIBS_DIR="${SCRIPT_DIR}/app/src/main/jniLibs"

# Pinned Android sidecar revisions (updated when sidecar repos land Android fixes).
COLLIESOCKET_REPO="${COLLIESOCKET_REPO:-https://github.com/0cwa/colliesocket.git}"
COLLIESOCKET_COMMIT="${COLLIESOCKET_COMMIT:-bab543c14f4e8c1642913b8603150b7cb90994bc}"
COLLIESOCKET_TOOLCHAIN="${COLLIESOCKET_TOOLCHAIN:-1.90.0}"

WHISTLE_REPO="${WHISTLE_REPO:-https://github.com/0cwa/collie-whistle.git}"
WHISTLE_COMMIT="${WHISTLE_COMMIT:-0649e595a2c00dd3633f1b7b1e1193b62db73690}"

CLOUDFLARED_VERSION="${CLOUDFLARED_VERSION:-2026.10.7}"
CLOUDFLARED_REPO="${CLOUDFLARED_REPO:-https://github.com/cloudflare/cloudflared.git}"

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

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/collie-pack-android-sidecars.XXXXXXXX")"
trap 'rm -rf "${WORK_DIR}"' EXIT

verify_16k_pie() {
    local bin="$1"
    if ! readelf -h "${bin}" | grep -q 'Type:[[:space:]]*DYN'; then
        echo "ERROR: ${bin} is not a PIE (DYN) executable" >&2
        exit 1
    fi
    if ! readelf -Wl "${bin}" | grep -q '0x4000'; then
        echo "ERROR: ${bin} does not have 16 KB (0x4000) LOAD alignment" >&2
        exit 1
    fi
}

stage_binary() {
    local src="$1"
    local dst="$2"
    if [[ ! -f "${src}" ]]; then
        echo "ERROR: missing sidecar binary: ${src}" >&2
        exit 1
    fi
    verify_16k_pie "${src}"
    install -m 0755 "${src}" "${dst}"
    echo "Staged $(basename "${dst}") ($(stat -c%s "${dst}") bytes, 16KB PIE) -> ${dst}"
}

checkout_pinned() {
    local name="$1"
    local local_dir="$2"
    local repo_url="$3"
    local commit="$4"
    local dst="${WORK_DIR}/${name}"
    mkdir -p "${dst}"

    if [[ -d "${local_dir}/.git" ]] && git -C "${local_dir}" cat-file -e "${commit}^{commit}" 2>/dev/null; then
        git -C "${local_dir}" archive "${commit}" | tar -x -C "${dst}"
    else
        git init -q "${dst}"
        git -C "${dst}" remote add origin "${repo_url}"
        git -C "${dst}" fetch --depth 1 origin "${commit}"
        git -C "${dst}" checkout -q FETCH_HEAD
    fi
}

require_ndk_linker() {
    local clang_prefix="$1"
    local linker="${NDK_TOOLCHAIN}/${clang_prefix}${ANDROID_API}-clang"
    if [[ ! -x "${linker}" ]]; then
        echo "ERROR: NDK linker not found at ${linker}" >&2
        echo "Set ANDROID_NDK_HOME or install NDK ${NDK_VERSION}." >&2
        exit 1
    fi
}

build_pack_rust_target() {
    local rust_target="$1"
    local clang_prefix="$2"
    local abi="$3"
    require_ndk_linker "${clang_prefix}"
    local linker="${NDK_TOOLCHAIN}/${clang_prefix}${ANDROID_API}-clang"
    local ar="${NDK_TOOLCHAIN}/llvm-ar"
    local target_upper
    target_upper="$(echo "${rust_target}" | tr '[:lower:]-' '[:upper:]_')"

    echo "=== Building collie-pack-headless & pack-tunnel for ${rust_target} (${abi}) ==="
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

    stage_binary "${CARGO_TARGET_DIR}/${rust_target}/release/collie-pack-headless" "${JNILIBS_DIR}/${abi}/libcollie_pack_headless.so"
    stage_binary "${CARGO_TARGET_DIR}/${rust_target}/release/pack-tunnel" "${JNILIBS_DIR}/${abi}/libpack_tunnel.so"
}

build_whistle_target() {
    local src_dir="$1"
    local rust_target="$2"
    local clang_prefix="$3"
    local abi="$4"
    require_ndk_linker "${clang_prefix}"
    local linker="${NDK_TOOLCHAIN}/${clang_prefix}${ANDROID_API}-clang"
    local target_upper
    target_upper="$(echo "${rust_target}" | tr '[:lower:]-' '[:upper:]_')"

    echo "=== Building collie-whistle (${WHISTLE_COMMIT:0:12}) for ${rust_target} (${abi}) ==="
    (
        cd "${src_dir}"
        env \
            "CARGO_TARGET_${target_upper}_LINKER=${linker}" \
            "CARGO_TARGET_${target_upper}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384" \
            cargo build --locked --release --target "${rust_target}" --bin collie-whistle
    )
    stage_binary "${CARGO_TARGET_DIR}/${rust_target}/release/collie-whistle" "${JNILIBS_DIR}/${abi}/libcollie_whistle.so"
}

build_colliesocket_target() {
    local src_dir="$1"
    local rust_target="$2"
    local clang_prefix="$3"
    local abi="$4"
    require_ndk_linker "${clang_prefix}"
    local cc="${NDK_TOOLCHAIN}/${clang_prefix}${ANDROID_API}-clang"
    local cxx="${NDK_TOOLCHAIN}/${clang_prefix}${ANDROID_API}-clang++"
    local ar="${NDK_TOOLCHAIN}/llvm-ar"
    local ranlib="${NDK_TOOLCHAIN}/llvm-ranlib"
    local target_upper
    target_upper="$(echo "${rust_target}" | tr '[:lower:]-' '[:upper:]_')"
    local target_under="${rust_target//-/_}"

    echo "=== Building colliesocket (${COLLIESOCKET_COMMIT:0:12}) for ${rust_target} (${abi}) ==="
    (
        cd "${src_dir}"
        env \
            "ANDROID_NDK_ROOT=${ANDROID_NDK_HOME}" \
            "CARGO_TARGET_${target_upper}_LINKER=${cc}" \
            "CARGO_TARGET_${target_upper}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384" \
            "CC_${target_under}=${cc}" \
            "CXX_${target_under}=${cxx}" \
            "AR_${target_under}=${ar}" \
            "RANLIB_${target_under}=${ranlib}" \
            cargo "+${COLLIESOCKET_TOOLCHAIN}" build --locked --release --target "${rust_target}" --bin mollysocket
    )
    stage_binary "${CARGO_TARGET_DIR}/${rust_target}/release/mollysocket" "${JNILIBS_DIR}/${abi}/libcolliesocket.so"
}

build_cloudflared_target() {
    local src_dir="$1"
    local goarch="$2"
    local clang_prefix="$3"
    local abi="$4"
    require_ndk_linker "${clang_prefix}"
    local cc="${NDK_TOOLCHAIN}/${clang_prefix}${ANDROID_API}-clang"
    local out="${WORK_DIR}/cloudflared-${abi}"

    echo "=== Building cloudflared (${CLOUDFLARED_VERSION}) for android/${goarch} (${abi}) ==="
    (
        cd "${src_dir}"
        env \
            GOOS=android \
            GOARCH="${goarch}" \
            CGO_ENABLED=1 \
            CC="${cc}" \
            CGO_LDFLAGS="-Wl,-z,max-page-size=16384" \
            go build -buildvcs=false -trimpath \
                -ldflags="-s -w -X main.Version=${CLOUDFLARED_VERSION}" \
                -o "${out}" ./cmd/cloudflared
    )
    stage_binary "${out}" "${JNILIBS_DIR}/${abi}/libcloudflared.so"
}

# 1. Pack headless & pack-tunnel
if [[ -n "${PREBUILT_PACK_HEADLESS_ARM64:-}" && -n "${PREBUILT_PACK_TUNNEL_ARM64:-}" ]]; then
    stage_binary "${PREBUILT_PACK_HEADLESS_ARM64}" "${JNILIBS_DIR}/arm64-v8a/libcollie_pack_headless.so"
    stage_binary "${PREBUILT_PACK_TUNNEL_ARM64}" "${JNILIBS_DIR}/arm64-v8a/libpack_tunnel.so"
else
    build_pack_rust_target "aarch64-linux-android" "aarch64-linux-android" "arm64-v8a"
fi

if [[ -n "${PREBUILT_PACK_HEADLESS_X86_64:-}" && -n "${PREBUILT_PACK_TUNNEL_X86_64:-}" ]]; then
    stage_binary "${PREBUILT_PACK_HEADLESS_X86_64}" "${JNILIBS_DIR}/x86_64/libcollie_pack_headless.so"
    stage_binary "${PREBUILT_PACK_TUNNEL_X86_64}" "${JNILIBS_DIR}/x86_64/libpack_tunnel.so"
else
    build_pack_rust_target "x86_64-linux-android" "x86_64-linux-android" "x86_64"
fi

# 2. Collie Whistle
if [[ -n "${PREBUILT_WHISTLE_ARM64:-}" && -n "${PREBUILT_WHISTLE_X86_64:-}" ]]; then
    stage_binary "${PREBUILT_WHISTLE_ARM64}" "${JNILIBS_DIR}/arm64-v8a/libcollie_whistle.so"
    stage_binary "${PREBUILT_WHISTLE_X86_64}" "${JNILIBS_DIR}/x86_64/libcollie_whistle.so"
else
    checkout_pinned "collie-whistle" "${WHISTLE_SRC:-$HOME/Dev/collie-whistle}" "${WHISTLE_REPO}" "${WHISTLE_COMMIT}"
    build_whistle_target "${WORK_DIR}/collie-whistle" "aarch64-linux-android" "aarch64-linux-android" "arm64-v8a"
    build_whistle_target "${WORK_DIR}/collie-whistle" "x86_64-linux-android" "x86_64-linux-android" "x86_64"
fi

# 3. CollieSocket
if [[ -n "${PREBUILT_MOLLYSOCKET_ARM64:-}" && -n "${PREBUILT_MOLLYSOCKET_X86_64:-}" ]]; then
    stage_binary "${PREBUILT_MOLLYSOCKET_ARM64}" "${JNILIBS_DIR}/arm64-v8a/libcolliesocket.so"
    stage_binary "${PREBUILT_MOLLYSOCKET_X86_64}" "${JNILIBS_DIR}/x86_64/libcolliesocket.so"
else
    checkout_pinned "colliesocket" "${COLLIESOCKET_SRC:-$HOME/Dev/colliesocket}" "${COLLIESOCKET_REPO}" "${COLLIESOCKET_COMMIT}"
    build_colliesocket_target "${WORK_DIR}/colliesocket" "aarch64-linux-android" "aarch64-linux-android" "arm64-v8a"
    build_colliesocket_target "${WORK_DIR}/colliesocket" "x86_64-linux-android" "x86_64-linux-android" "x86_64"
fi

# 4. cloudflared
if [[ -n "${PREBUILT_CLOUDFLARED_ARM64:-}" && -n "${PREBUILT_CLOUDFLARED_X86_64:-}" ]]; then
    stage_binary "${PREBUILT_CLOUDFLARED_ARM64}" "${JNILIBS_DIR}/arm64-v8a/libcloudflared.so"
    stage_binary "${PREBUILT_CLOUDFLARED_X86_64}" "${JNILIBS_DIR}/x86_64/libcloudflared.so"
else
    checkout_pinned "cloudflared" "${CLOUDFLARED_SRC:-/nonexistent}" "${CLOUDFLARED_REPO}" "${CLOUDFLARED_VERSION}"
    build_cloudflared_target "${WORK_DIR}/cloudflared" "arm64" "aarch64-linux-android" "arm64-v8a"
    build_cloudflared_target "${WORK_DIR}/cloudflared" "amd64" "x86_64-linux-android" "x86_64"
fi

echo "=== Staged jniLibs summary ==="
echo "colliesocket=${COLLIESOCKET_COMMIT} whistle=${WHISTLE_COMMIT} cloudflared=${CLOUDFLARED_VERSION}"
ls -lh "${JNILIBS_DIR}/arm64-v8a" "${JNILIBS_DIR}/x86_64"
