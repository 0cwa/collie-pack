# Historical review preparation

This records the initial repository-import review scopes and branch names. It
does not describe current PR or review status; use `docs/SPEC.md` and repository
PR metadata for current work.

At the time of this record, these review drafts were unposted. The branches and
scopes below describe the initial repository import only.

## Collie Pack

- Repository: 0cwa/collie-pack.
- Head: work/tauri-host-foundation.
- Base: main.
- [Compare the branch](https://github.com/0cwa/collie-pack/compare/main...work/tauri-host-foundation).
- [Draft PR text](../handoff/pr-draft-v1.md).

This PR establishes the app repository, moves the product/architecture records,
qualifies server dependencies and preserves import provenance. It does not add
a functioning Tauri app. Review the ownership boundary, source pins and remaining
native-host gates.

## CollieSocket

- Repository: 0cwa/colliesocket.
- Head: work/encrypted-push-v1.
- Base: main.
- [Compare the branch](https://github.com/0cwa/colliesocket/compare/main...work/encrypted-push-v1).

That PR contains the encrypted sender/server work and library boundary. Its
final tree removes the app design and product-direction records and points to
Collie Pack. Historical commits remain reachable; no history rewrite is needed
to obtain a server-focused PR diff.

## CodeRabbit and test status

The branches are prepared for in-repository PRs when the user is ready.
No PR has been opened and no CodeRabbit review has been requested or claimed.
CodeRabbit installation/access for this private repository is not established
by these source changes.

Import checks validate path coverage, hashes, local links, repository-qualified
pins and unchanged server/protocol inputs. They do not replace runtime tests.
Tauri, Android host/device/WebView, provider/distributor, KDE, tunnel and combined
acceptance remain NOT RUN. Server test results keep their original source pins.

