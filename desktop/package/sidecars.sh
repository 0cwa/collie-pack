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
    digest=$(sed -n 's/^ *sha256: //p' "$desktop/flatpak/im.collie.Pack.yml") ;;
  Darwin/arm64)
    asset=cloudflared-darwin-arm64.tgz
    digest=9a01239dc2fbdb1af4b7ea7230db612069ae2e6a2ca4466ee70e18b04b7156e3 ;;
  Darwin/x86_64)
    asset=cloudflared-darwin-amd64.tgz
    digest=f64432dc7b116f78f70853900cc2bb2fd8bc2d9b38acd704b23dcdce2cacfa97 ;;
  MINGW*/x86_64|MSYS*/x86_64)
    # OpenSSL for MSVC needs native Perl. Git Bash puts its minimal Perl first.
    export OPENSSL_SRC_PERL="${OPENSSL_SRC_PERL:-C:/Strawberry/perl/bin/perl.exe}"
    "$OPENSSL_SRC_PERL" -MLocale::Maketext::Simple -e 'die "Expected native Windows Perl" unless $^O eq "MSWin32"'
    suffix=.exe
    asset=cloudflared-windows-amd64.exe
    digest=6957105acaf646bd45a85f651057bde93738a7124dc41d6324f8abfe530a7264 ;;
  *) echo "Unsupported native package platform: $system/$arch" >&2; exit 1 ;;
esac
export CARGO_TARGET_DIR="$work/native-target"
sources=$(mktemp -d "$work/native-sources.XXXXXXXX")
trap 'rm -rf "$sources"' EXIT
# CI machines sometimes lose name lookup for a moment.
fetch() { for wait in 5 20 60; do "$@" && return; sleep "$wait"; done; "$@"; }
for entry in 'collie-whistle WHISTLE collie-whistle' 'colliesocket COLLIESOCKET mollysocket' 'collie-barkup BARKUP collie-barkup'; do
  read -r repo key binary <<< "$entry"
  rev=$(sed -n "s/^${key}_COMMIT=//p" "$desktop/test/build-sidecars.sh")
  [[ "$rev" =~ ^[0-9a-f]{40}$ ]]
  src="$sources/$repo"
  git init -q "$src"
  fetch git -C "$src" fetch --quiet --depth=1 "https://github.com/0cwa/$repo.git" "$rev"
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
cargo build --manifest-path "$desktop/Cargo.toml" --locked --release -p pack-tunnel --bin pack-tunnel
install -m755 "$CARGO_TARGET_DIR/release/pack-tunnel$suffix" "$out/pack-tunnel$suffix"
url=$(sed -n 's/^ *url: //p' "$desktop/flatpak/im.collie.Pack.yml")
fetch curl --fail --location "${url%/*}/$asset" --output "$sources/$asset"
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
