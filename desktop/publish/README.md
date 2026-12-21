# Collie Pack Flatpak page

Serve `site/` locally to preview the proposed `flatpak.collie.im` page. The checked-in
HTML is the preview and has no install download. CSS tokens are in
`site/assets/site.css`. The logo and OFL-licensed Manrope and Sora files match
the existing Collie distribution page.

## Publish on GitHub Pages

In **Settings → Pages**, choose **GitHub Actions** as the source. Set the
repository Actions variable `PACK_SIGNING_FINGERPRINT` to the approved
OpenPGP fingerprint. If the `github-pages` environment restricts deployments
by ref, allow the release tags and `main`. GitHub requires an eligible plan
to serve Pages from a private repository. Choose the public Pages URL before
the first release and keep it stable for installed clients.

When changing the GNOME runtime, coordinate the merge with the replacement
signed release. Both publication and manual retries use the runtime check
from `main` against the latest stable release. While the versions differ,
the existing page stays online but the workflow cannot restage that release.

Build the app with the pinned sidecars, then sign the exported OSTree app
commit and repository summary with the same release key used for previous
builds. Publish the exact Pack source and complete corresponding source for
the shipped build, including both sidecars, at the URLs in the manifest.
Use publicly accessible HTTPS links that accept an anonymous HEAD request.

Attach these three assets to a draft GitHub release before publishing it as
the latest stable release. The tag must point to the Pack commit used to build
the app.

- `collie-pack-flatpak-repo.tar.gz` containing the signed `repo/` root
  (`tar -C /path/to/export-parent -czf collie-pack-flatpak-repo.tar.gz repo`).
- `collie-pack-release.json` with the fields below. Set `release_id` to the
  release tag and `repository_url` to the Pages URL followed by `/repo/`.
- `collie-pack.gpg` with the exported public key.

Publishing the release triggers **Publish Flatpak repository**, which reads
the latest stable release, validates the assets, installs the signed app in an
isolated Flatpak installation, and deploys the page and repository together.
Run the workflow manually from `main` to publish an existing latest release
or retry after a configuration change. If release publication is automated,
use a GitHub App or another credential that emits workflow events.

Install once from the page's `.flatpakref`. Updates use the same remote and
app branch in Discover or with `flatpak update --user dev.collie.Pack`.
Verify the first deployment by installing from the public URL, then verify
the next release by updating that installation.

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
Flatpak remote. It installs the signed app without pulling its runtime and
checks the installed commit. Release approval includes checking that the
public sources are complete. Run the stage step on a fresh export again if
staging fails.

The output has `index.html`, `assets/`, an adjacent `dev.collie.Pack.flatpakref`,
the public key, `.nojekyll` and `repo/`. A static host can serve the whole tree or
serve the same repository export at the approved repository URL. In both cases
keep the adjacent ref, assets, and the relative repository signature link
available at the page's origin. This command stages files locally and does not
deploy them.
