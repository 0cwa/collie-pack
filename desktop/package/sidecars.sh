#!/usr/bin/env bash
# Build the pinned native programs into BIN_DIR, reusing one Cargo target in WORK_DIR.
set -eo pipefail
out=${1:?usage: sidecars.sh BIN_DIR WORK_DIR}
work=${2:?usage: sidecars.sh BIN_DIR WORK_DIR}
mkdir -p "$out" "$work"
out=$(cd "$out" && pwd)
work=$(cd "$work" && pwd)
desktop=$(cd "$(dirname "$0")/.." && pwd)
system=$(uname -s)
arch=$(uname -m)
suffix=
case "$system/$arch" in
  Linux/x86_64)
    asset=cloudflared-linux-amd64
    digest=$(sed -n 's/^ *sha256: //p' "$desktop/flatpak/dev.collie.Pack.yml") ;;
  Darwin/arm64)
    asset=cloudflared-darwin-arm64.tgz
    digest=3586ccf397e98e5f437e60e7c307ca6ac463e110580503af8bb8e6f9ebf831bd ;;
  Darwin/x86_64)
    asset=cloudflared-darwin-amd64.tgz
    digest=02f3edfd87684dd5b705607688e4eb4b323f6e777b81e7b3a85af556aa356848 ;;
  MINGW*/x86_64|MSYS*/x86_64)
    # OpenSSL for MSVC needs native Perl. Git Bash puts its minimal Perl first.
    export OPENSSL_SRC_PERL="${OPENSSL_SRC_PERL:-C:/Strawberry/perl/bin/perl.exe}"
    "$OPENSSL_SRC_PERL" -MLocale::Maketext::Simple -e 'die "Expected native Windows Perl" unless $^O eq "MSWin32"'
    suffix=.exe
    asset=cloudflared-windows-amd64.exe
    digest=2493dbc168923bb3e59e5e7716f71deced92992eea9acd6e9d74f84ac7751343 ;;
  *) echo "Unsupported native package platform: $system/$arch" >&2; exit 1 ;;
esac
export CARGO_TARGET_DIR="$work/native-target"
sources=$(mktemp -d "$work/native-sources.XXXXXXXX")
trap 'rm -rf "$sources"' EXIT
for entry in 'collie-whistle WHISTLE collie-whistle' 'colliesocket COLLIESOCKET mollysocket' 'collie-barkup BARKUP collie-barkup'; do
  read -r repo key binary <<< "$entry"
  rev=$(sed -n "s/^${key}_COMMIT=//p" "$desktop/test/build-sidecars.sh")
  if [[ -n "$suffix" && "$repo" == colliesocket ]]; then
    # Use the same Windows ACL implementation as pack-core.
    rev=$(sed -n 's/^collie-windows-private-files = .*rev = "\([0-9a-f]*\)".*/\1/p' "$desktop/core/Cargo.toml")
  fi
  if [[ -n "$suffix" && "$repo" == collie-barkup ]]; then
    rev=13f7ed5204981049e8d2af13c51cb53b64773599
  fi
  [[ "$rev" =~ ^[0-9a-f]{40}$ ]]
  src="$sources/$repo"
  git init -q "$src"
  git -C "$src" fetch --quiet --depth=1 "https://github.com/0cwa/$repo.git" "$rev"
  git -C "$src" checkout --quiet --detach "$rev"
  features=()
  if [[ "$system" != Linux && "$repo" == colliesocket ]]; then
    features=(--features openssl/vendored)
  fi
  cargo build --manifest-path "$src/Cargo.toml" --locked --release --bin "$binary" "${features[@]}"
  if [[ -n "$suffix" && "$repo" == colliesocket ]]; then
    cargo test --manifest-path "$src/crates/windows-private-files/Cargo.toml"
  fi
  install -m755 "$CARGO_TARGET_DIR/release/$binary$suffix" "$out/$repo$suffix"
done
url=$(sed -n 's/^ *url: //p' "$desktop/flatpak/dev.collie.Pack.yml")
curl --fail --location "${url%/*}/$asset" --output "$sources/$asset"
(
  cd "$sources"
  if [[ "$system" == Darwin ]]; then
    echo "$digest  $asset" | shasum -a 256 -c -
    tar -xzf "$asset" cloudflared
    install -m755 cloudflared "$out/cloudflared"
  else
    echo "$digest  $asset" | sha256sum --check
    install -m755 "$asset" "$out/cloudflared$suffix"
  fi
)
