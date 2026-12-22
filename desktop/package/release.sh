#!/usr/bin/env bash
# Attach the four installers and one SHA256SUMS to a draft release that already holds the Flatpak.
#   release.sh check TAG         confirm the draft is ready for this commit
#   release.sh attach TAG DIR    upload DIR's installers and rewrite SHA256SUMS
# Never touches a published release. Needs gh, jq, and GITHUB_REPOSITORY and GITHUB_SHA.
set -euo pipefail
usage='usage: release.sh check|attach TAG [DIR]'
mode=${1:?$usage}
tag=${2:?$usage}
repo=${GITHUB_REPOSITORY:?}
flatpak=dev.collie.Pack.flatpak
fail() { echo "$*" >&2; exit 1; }

version=$(jq -r .version "$(dirname "$0")/../app/tauri.conf.json")
[[ "$tag" == "v$version" || "$tag" == "v$version-"* ]] || fail "$tag does not match Pack version $version"

require_draft() {
  local release target commit
  release=$(gh release view "$tag" --repo "$repo" --json isDraft,targetCommitish,assets)
  [[ $(jq -r .isDraft <<< "$release") == true ]] || fail "$tag is already published"
  # An existing tag decides what a release points at. Otherwise GitHub creates it at the target.
  target=$(jq -r .targetCommitish <<< "$release")
  if [[ $(gh api "repos/$repo/git/matching-refs/tags/$tag" --jq "any(.[]; .ref == \"refs/tags/$tag\")") == true ]]; then
    target="refs/tags/$tag"
  fi
  commit=$(gh api --method GET "repos/$repo/commits" -f sha="$target" -F per_page=1 --jq '.[0].sha')
  [[ "$commit" == "$GITHUB_SHA" ]] || fail "$tag points at $commit but this run built $GITHUB_SHA"
  for name in "$flatpak" SHA256SUMS; do
    jq -e --arg name "$name" 'any(.assets[]; .name == $name)' <<< "$release" > /dev/null ||
      fail "Attach $name to the $tag draft first"
  done
}

require_draft
[[ "$mode" == check ]] && exit
[[ "$mode" == attach ]] || fail "$usage"

cd "${3:?$usage}"
installers=(
  "Collie-Pack-$version-Linux-x86_64.AppImage"
  "Collie-Pack-$version-macOS-arm64.dmg"
  "Collie-Pack-$version-macOS-x86_64.dmg"
  "Collie-Pack-$version-Windows-x86_64.exe"
)
for name in "${installers[@]}"; do [[ -s "$name" ]] || fail "Missing $name"; done
gh release download "$tag" --repo "$repo" --pattern "$flatpak" --pattern SHA256SUMS --clobber
grep -F "$flatpak" SHA256SUMS | sha256sum --check --strict -
sha256sum "$flatpak" "${installers[@]}" > SHA256SUMS
# Check again: the draft may have been published or moved since the download started.
require_draft
gh release upload "$tag" --repo "$repo" --clobber "${installers[@]}"
# Replacing a file deletes the old one first, so a failure here can leave none.
gh release upload "$tag" --repo "$repo" --clobber SHA256SUMS ||
  fail "SHA256SUMS may be missing from $tag. Attach one for $flatpak again, then rerun."

# Compare what GitHub stored with the files and checksums people will download.
require_draft
stored=$(gh release view "$tag" --repo "$repo" --json assets)
while read -r digest name; do
  [[ $(jq -r --arg name "$name" '.assets[] | select(.name == $name).digest' <<< "$stored") == "sha256:$digest" ]] ||
    fail "GitHub stored a different $name"
done < <(cat SHA256SUMS; sha256sum SHA256SUMS)
cat SHA256SUMS
