#!/usr/bin/env bash
# Build and sign a local release APK using the keystore in
# ~/.local/share/collie-pack/signing/collie-pack.p12 and the password stored
# in the desktop keyring (secret-tool service=collie-pack-signing key=keystore-password).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SIGN_DIR="${COLLIE_PACK_SIGNING_DIR:-$HOME/.local/share/collie-pack/signing}"
KEYSTORE="${COLLIE_PACK_KEYSTORE_PATH:-$SIGN_DIR/collie-pack.p12}"
FP_FILE="${SIGN_DIR}/certificate.sha256"
ALIAS="${COLLIE_PACK_KEY_ALIAS:-collie-pack-release}"
OUT_DIR="${1:-${SCRIPT_DIR}/app/build/outputs/release-dist}"

if [[ ! -f "${KEYSTORE}" ]]; then
    echo "ERROR: signing keystore not found at ${KEYSTORE}" >&2
    exit 1
fi

PW="${COLLIE_PACK_KEYSTORE_PASSWORD:-$(secret-tool lookup service collie-pack-signing key keystore-password)}"
if [[ -z "${PW}" ]]; then
    echo "ERROR: could not read signing password from keyring (service=collie-pack-signing key=keystore-password)" >&2
    exit 1
fi

export COLLIE_PACK_KEYSTORE_PATH="${KEYSTORE}"
export COLLIE_PACK_KEYSTORE_PASSWORD="${PW}"
export COLLIE_PACK_KEY_ALIAS="${ALIAS}"
export COLLIE_PACK_KEY_PASSWORD="${COLLIE_PACK_KEY_PASSWORD:-$PW}"
unset PW

cd "${SCRIPT_DIR}"
./gradlew :app:assembleRelease --no-daemon -Dorg.gradle.jvmargs="-Xmx4g"

APK_SRC="${SCRIPT_DIR}/app/build/outputs/apk/release/app-release.apk"
if [[ ! -f "${APK_SRC}" ]]; then
    echo "ERROR: signed release APK not produced at ${APK_SRC}" >&2
    exit 1
fi

ANDROID_SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}"
APKSIGNER="$(ls "${ANDROID_SDK}"/build-tools/*/apksigner | sort -V | tail -n1)"
VERIFY_OUT="$("${APKSIGNER}" verify --print-certs "${APK_SRC}")"
echo "${VERIFY_OUT}"

if [[ -f "${FP_FILE}" ]]; then
    EXPECTED_SHA256="$(tr -d '[:space:]' < "${FP_FILE}" | tr '[:upper:]' '[:lower:]')"
    ACTUAL_SHA256="$(echo "${VERIFY_OUT}" | awk '/certificate SHA-256 digest:/ {print tolower($NF); exit}')"
    if [[ "${ACTUAL_SHA256}" != "${EXPECTED_SHA256}" ]]; then
        echo "ERROR: APK cert SHA-256 (${ACTUAL_SHA256}) does not match expected (${EXPECTED_SHA256})" >&2
        exit 1
    fi
    echo "Verified signing certificate SHA-256: ${ACTUAL_SHA256}"
fi

VERSION_NAME="${COLLIE_PACK_VERSION_NAME:-0.2.0}"
mkdir -p "${OUT_DIR}"
APK_DST="${OUT_DIR}/collie-pack-android-${VERSION_NAME}.apk"
cp "${APK_SRC}" "${APK_DST}"
(cd "${OUT_DIR}" && sha256sum "$(basename "${APK_DST}")" > SHA256SUMS)
echo "Signed release APK ready: ${APK_DST}"
cat "${OUT_DIR}/SHA256SUMS"
