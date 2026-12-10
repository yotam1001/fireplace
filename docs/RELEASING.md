# Releasing Fireplace

For maintainers. Users do not need any of this.

## Cutting a release

1. `npm run version:set 0.1.2` sets the version in `package.json`, `package-lock.json`,
   `src-tauri/tauri.conf.json`, both `Cargo.toml` files and `Cargo.lock`.
2. Write the notes in `release-notes/0.1.2.md` (plain text; shown in the app and on the release).
3. Commit both on master and push.
4. Then either:
   - **GitHub Actions:** `git tag v0.1.2 && git push origin v0.1.2`. The `Release` workflow
     (`.github/workflows/release.yml`) checks that the tag matches the version, runs
     `npm test`, builds and signs the NSIS installer with
     [`tauri-apps/tauri-action@v1`](https://github.com/tauri-apps/tauri-action) and publishes it,
     its `.sig` and `latest.json` as a release of `fireplace-releases`. It needs
     `RELEASES_TOKEN` (below).
   - **This PC:** `npm run release` (`scripts/release.ps1`). It requires a clean master, runs
     `npm test`, builds with the signing key from `%USERPROFILE%\.fireplace-signing\`, writes
     `latest.json`, creates the release in `fireplace-releases` with `gh` and pushes the tag
     (the workflow that tag starts sees the release exists and does nothing).
     `npm run release -- -DryRun` builds everything without publishing.

v0.1.1 was published with the local script. The workflow's build-and-publish path has not run
yet (it needs `RELEASES_TOKEN`); watch the first tagged release made through it.

Publishing a release makes it the one every installed copy updates to; there is no staged
rollout. To withdraw a bad release, delete it (or mark an older one as *Latest*) in
`fireplace-releases`.

## The `RELEASES_TOKEN` secret

The workflow runs in this repository but publishes to another one, which the built-in
`GITHUB_TOKEN` cannot write to. Create a token limited to that one repository:

1. GitHub → **Settings → Developer settings → Personal access tokens → Fine-grained tokens →
   Generate new token**.
2. Name: `fireplace-releases publishing`. Resource owner: **yotam1001**. Expiration: your
   choice (a year is reasonable; the workflow fails with a clear message once it expires).
3. Repository access: **Only select repositories → `yotam1001/fireplace-releases`**.
4. Permissions → Repository permissions: **Contents: Read and write**. (Metadata: Read-only is
   added automatically.) Nothing else.
5. Generate, copy the token, then in **this** repository open **Settings → Secrets and variables
   → Actions → New repository secret**, name it `RELEASES_TOKEN` and paste the token.
   (Or: `gh secret set RELEASES_TOKEN -R yotam1001/fireplace`
   and paste it at the prompt.)

## The signing key

Updates are signed with a private key that lives only on the release PC, in
`%USERPROFILE%\.fireplace-signing\` (`fireplace-updater.key`, its password in
`fireplace-updater.key.password`, and the public key `fireplace-updater.key.pub`). The folder
is readable only by your Windows account. The same key and password are stored as the
encrypted Actions secrets `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`
of this repository, which GitHub never shows again.

> **Back the key folder up somewhere safe (an encrypted drive or a password manager).** If the
> key or its password is lost, installed copies of Fireplace can never receive another update:
> they accept only installers signed with this key, and a new key would mean every user
> reinstalling by hand. Never commit it, and never put it anywhere public.

## Trying an update locally

A copy started with `FIREPLACE_DATA_DIR` (its own data folder) may also be given
`FIREPLACE_UPDATE_ENDPOINT=http://127.0.0.1:<port>/latest.json` to read a manifest served from
this PC. Anything else is ignored (another host, https, the normal data folder), and the
signature is still checked against the real public key, so a test installer must be signed
with the real key.

