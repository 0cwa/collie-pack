# Collie Pack

<img src="desktop/ui/assets/collie-icon.png" width="64" height="64" alt="Three Collies icon">

Collie Pack is the self-hosted companion for Collie push notifications and
optional encrypted backups. It runs
[CollieSocket](https://github.com/0cwa/colliesocket) (linked Signal device notifications
and phone pairing), [Collie Whistle](https://github.com/0cwa/collie-whistle)
(ntfy-compatible push server) and optional
[Collie Barkup](https://github.com/0cwa/collie-barkup) (experimental encrypted
V2 phone backups) as independent sidecars, with optional remote phone routes
(`tuns.sh`, Cloudflare Tunnel, Tailscale Funnel or your own HTTPS address) to a
token-guarded second provider.

Pack includes a Tauri 2 desktop application (Linux Flatpak first, plus Linux
AppImage, macOS DMG and Windows NSIS), a headless Linux CLI and web UI
(`collie-pack-headless`), rootless Docker/Podman Compose and Quadlet, hosted
Linux user services and an Android spare-phone host (`android/`).

Start with the [suite plan](docs/SPEC.md) for product decisions, implementation
status and remaining acceptance work. Collie Fetch is the separate planned
Android distributor; older records used that name for Pack.

## Install the desktop app

Open the newest `v…` release on the
[releases page](https://github.com/0cwa/collie-pack/releases) and download the
file for your computer. Releases up to v0.4.0 only have the Flatpak.
`android-v…` releases are the Android spare-phone host.

Android releases up to v0.4.0 were `dev.collie.pack`. Later ones are
`im.collie.pack`, which Android installs as a separate app. Stop hosting in the
old app and uninstall it, then set up the new one and pair your phones again.

| Computer | File |
| --- | --- |
| Linux, as a sandboxed Flatpak app | `im.collie.Pack.flatpak` |
| Linux, one file with nothing to install | `Collie-Pack-…-Linux-x86_64.AppImage` |
| Mac with Apple silicon (M1 or later) | `Collie-Pack-…-macOS-arm64.dmg` |
| Mac with an Intel processor | `Collie-Pack-…-macOS-x86_64.dmg` |
| Windows, 64-bit Intel or AMD | `Collie-Pack-…-Windows-x86_64.exe` |

**The Mac and Windows files are not signed by a registered developer**, so both
systems warn before opening them. Only continue if the file came from the
releases page above and its checksum matches.

To check a download, compare its SHA-256 with the line for that file in
`SHA256SUMS`:

- Linux: `sha256sum --check --ignore-missing SHA256SUMS`
- Mac: `shasum -a 256 Collie-Pack-*.dmg`
- Windows PowerShell: `Get-FileHash .\Collie-Pack-*.exe`

**Flatpak.** With [Flathub set up](https://flathub.org/setup), run
`flatpak install --user --bundle im.collie.Pack.flatpak`.

Up to v0.4.0 the Flatpak was called `dev.collie.Pack`. To keep your pairing,
move its data after installing the new one and before opening it:

```sh
flatpak kill dev.collie.Pack
mv -T ~/.var/app/dev.collie.Pack ~/.var/app/im.collie.Pack &&
cd ~/.var/app/im.collie.Pack/data/collie-pack &&
sed -i 's|/dev\.collie\.Pack/|/im.collie.Pack/|' colliesocket/config.toml &&
rm -f background-requested ~/.config/autostart/dev.collie.Pack.desktop &&
flatpak uninstall --user dev.collie.Pack
```

Pack then asks again to run in the background.

If it says "Directory not empty", the new app was already opened and nothing
has been moved. Run `flatpak kill im.collie.Pack`, rename
`~/.var/app/im.collie.Pack`, then run the commands again.

**AppImage.** Allow the file to run, then open it:

```sh
chmod +x Collie-Pack-*-Linux-x86_64.AppImage
./Collie-Pack-*-Linux-x86_64.AppImage
```

It needs glibc 2.39 or later, such as Ubuntu 24.04, Debian 13 or Fedora 40. If
it cannot mount itself, add `--appimage-extract-and-run` to the command. On an
older system use the Flatpak.

**Mac.** Open the disk image and drag **Collie Pack** to **Applications**. Open
it once. macOS says it cannot check the app for malicious software. Close that
message, open **System Settings → Privacy & Security**, scroll to **Security**
and choose **Open Anyway**. The button stays for about an hour after you try to
open the app.

**Windows.** Run the installer. If **Windows protected your PC** appears,
choose **More info → Run anyway**. Windows 11 with Smart App Control on may
block the installer with no way to continue.

Automated checks install or open each package on Ubuntu 24.04, macOS 15 (Apple
silicon and Intel) and Windows Server 2022, then start the bundled services.
Other versions, the warnings above and pairing a real phone from these packages
have not been tested. Pack does not update itself: download the new file to
update.

## Build and operate

| Route | Guide |
| --- | --- |
| Desktop application, Flatpak, native packages, headless CLI/web UI and Reach from anywhere | [desktop/README.md](desktop/README.md) |
| Rootless Docker/Podman Compose and Quadlet | [compose/README.md](compose/README.md) |
| Hosted Linux user services | [hosted/README.md](hosted/README.md) |
| Android spare-phone host | [`android/`](android/) (see [Other hosts](docs/SPEC.md#other-hosts)) |
| Repository ownership and sidecar pins | [REPOSITORY_BOUNDARIES.md](docs/REPOSITORY_BOUNDARIES.md) |

- **Verified paths:** Linux desktop checks (`cargo fmt`, `clippy`, workspace and
  headless `pack-core` tests), GNOME 49 Flatpak install and Barkup supervisor
  smoke checks, and Compose/Quadlet configuration checks
  (`compose/test-config.py`).
- **Experimental or pending verification:** Collie Barkup phone backups are
  experimental; prebuilt `ghcr.io/0cwa/collie-pack-*` OCI images are not
  published yet (Compose currently requires building locally); phone pairing from
  the macOS and Windows packages, full ARM64 Compose runs, Android spare-phone
  hosting and live phone/tunnel acceptance remain pending.

The suite plan takes precedence over historical records in `handoff/` and
[`provenance/architecture`](provenance/architecture/README.md).

## Collie projects

- [collieim-android](https://github.com/0cwa/collieim-android) — Android app ([collie.im](https://collie.im), [F-Droid](https://repo.collie.im/))
- [Collie-Desktop](https://github.com/0cwa/Collie-Desktop) — Desktop messenger
- [colliesocket](https://github.com/0cwa/colliesocket) — Signal-facing encrypted push sender and pairing relay
- [collie-whistle](https://github.com/0cwa/collie-whistle) — Standalone ntfy-compatible UnifiedPush server
- [collie-barkup](https://github.com/0cwa/collie-barkup) — Encrypted V2 backup sidecar
- [collie-howl](https://github.com/0cwa/collie-howl) — Write-only encrypted debug-log drop box
- [Collieglot](https://github.com/0cwa/Collieglot) — On-device Android translation companion
- [SpeechDog](https://github.com/0cwa/SpeechDog) — On-device offline speech-to-text companion for Android
- [collie-release-engineering](https://github.com/0cwa/collie-release-engineering) — Release engineering and F-Droid repo

## Community and contributing

- **Matrix:** [#collieim:worldethicaldataforum.org](https://matrix.to/#/#collieim:worldethicaldataforum.org)
- **Q&A and discussions:** [collieim-android discussions](https://github.com/0cwa/collieim-android/discussions)
- **Bug reports and pull requests:** Open Pack issues and PRs in
  [collie-pack/issues](https://github.com/0cwa/collie-pack/issues). Make sidecar
  changes in the repository that owns each component (see
  [docs/REPOSITORY_BOUNDARIES.md](docs/REPOSITORY_BOUNDARIES.md)). Before
  opening a desktop PR, run the local checks from `desktop/`:

  ```sh
  cargo fmt --all -- --check
  cargo clippy --locked --workspace --all-targets -- -D warnings
  cargo test --locked --workspace
  cargo test --locked -p pack-core --no-default-features --features headless
  ```

- **Security issues:** Report privately via
  [GitHub Security Advisories](https://github.com/0cwa/collie-pack/security/advisories/new).
- **Translations:** Translate Pack on
  [Hosted Weblate](https://hosted.weblate.org/projects/collie-im/pack/), next to
  Collie IM for Android. The desktop page and the Android app share the files in
  [`desktop/ui/i18n/`](desktop/ui/i18n/):

  [![Translation status](https://hosted.weblate.org/widget/collie-im/svg-badge.svg)](https://hosted.weblate.org/engage/collie-im/?utm_source=widget)

- **Support development:** [Liberapay](https://liberapay.com/Collie/) · [GitHub Sponsors](https://github.com/sponsors/0cwa)

## License and provenance

The imported material retains the source repository's
[AGPL-3.0-or-later license](LICENSE.txt). See [NOTICE.md](NOTICE.md) for origin
and attribution. The server source itself is not copied into this repository.
