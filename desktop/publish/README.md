# Collie Pack Flatpak page

Serve `site/` locally to preview the proposed `flatpak.collie.im` page. The checked-in
HTML is the preview and has no install download. CSS tokens are in
`site/assets/site.css`. The logo and OFL-licensed Manrope and Sora files match
the existing Collie distribution page.

## Stage a release

Use a fresh directory containing only the signed, static Flatpak export in
`repo/`. Keep the release input JSON and exported public OpenPGP key outside the
payload. With Python 3.9+, GnuPG and Flatpak installed, run:

```sh
python3 desktop/publish/stage.py --output /path/to/site \
  --release /path/to/approved-release.json --public-key /path/to/public-key.gpg
```

The release owner supplies the following JSON fields from the approved release.
All URLs must use HTTPS on a public hostname and include a non-root path. Use
URLs without credentials, explicit ports, query strings or fragments. Both source
links must be publicly accessible and approved for distribution.

| Field | Required value |
| --- | --- |
| `approved` | JSON boolean `true` after approval of the build, signing key and public corresponding source |
| `ref` | `app/dev.collie.Pack/x86_64/master` |
| `release_id` | Exact release ID or tag |
| `source_commit` | Full 40-character lowercase Pack Git commit |
| `flatpak_commit` | Full 64-character lowercase OSTree commit |
| `signing_fingerprint` | Full 40-character uppercase fingerprint of the exported public key |
| `pack_source_url` | Public HTTPS link whose path includes the exact Pack Git commit |
| `corresponding_source_url` | Public HTTPS link to this release's corresponding source, including the bundled components |
| `repository_url` | Public HTTPS URL serving the same signed `repo/` export |

The stage step checks the exported key, verifies the repository summary signature,
and matches the advertised ref, commit and runtime using an isolated local
Flatpak remote. It checks that the commit and its signature metadata are present.
Release approval includes an install test from the signed export to verify the
commit signature and installability, and a check that the public sources are
complete. Run the stage step on a fresh export again if staging fails.

The output has `index.html`, `assets/`, an adjacent `dev.collie.Pack.flatpakref`,
the public key, `.nojekyll` and `repo/`. A static host can serve the whole tree or
serve the same repository export at the approved repository URL. In both cases
keep the adjacent ref, assets, and the relative repository signature link
available at the page's origin. This command stages files locally and does not
deploy them.
