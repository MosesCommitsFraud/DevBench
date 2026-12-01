# Release Runbook

Releases are GitHub releases of this repository, built and published by
`.github/workflows/release.yml`. Installed desktop apps update from them through electron-updater.
Today the workflow builds the Windows x64 installer only.

## Cutting a release

1. Pick the version. It must be higher than every `v*` tag already in the repository, or
   electron-updater does not treat it as an update. Plain `X.Y.Z` is a stable release.
2. Tag the commit and push the tag:

   ```sh
   git tag v0.5.0 <commit>
   git push origin v0.5.0
   ```

   Or run **Release** from the Actions tab on the branch to release, with `version` set (for
   example `0.5.0`). It builds the branch's head commit and creates the tag with the release. It
   refuses a version whose tag already exists on another commit.

3. Watch the run. When it finishes, the release is published and installs find it on their next
   update check.

Nothing is committed back: the versions in the `package.json` files only change inside the build,
and the tag is the source of truth for the version.

To retract a release, delete it with its tag (`gh release delete v0.5.0 --cleanup-tag`). Installs
that already updated keep that version.

## What the workflow does

- **Resolve version** reads the version from the tag or the input and picks the update channel
  and whether the release is a prerelease (see below). Preview versions (`-pr.` or
  `-preview.<date>.<n>`) are refused, because the build gives them no update feed.
- **Desktop Windows x64** runs on `windows-latest`. It writes the version into the releasable
  `package.json` files (`scripts/update-release-package-versions.ts`), then builds the NSIS
  installer with `scripts/build-desktop-artifact.ts --platform win --target nsis --arch x64`.
  electron-builder writes the three files that ship:
  - `DevBench-<version>-x64.exe`, the installer,
  - `DevBench-<version>-x64.exe.blockmap`, which lets installs download only the changed blocks,
  - `latest.yml` (`nightly.yml` for nightly versions), the update manifest with the installer's
    size and sha512.

  The job checks that the manifest names this version and that the build's update feed is this
  repository, then hands the three files to the publish job.

- **Publish GitHub release** creates the release as a draft with GitHub's generated notes,
  attaches the files and only then publishes it, so the feed never offers a release without its
  manifest. A rerun after a failed upload finishes the existing draft. A published release is
  never changed.

## Channels

The app has two update channels. The version decides which one a build belongs to:

| Version                     | Channel   | GitHub release            | Who gets it                                         |
| --------------------------- | --------- | ------------------------- | --------------------------------------------------- |
| `X.Y.Z`                     | `latest`  | published, marked latest  | Every install on the stable channel                 |
| `X.Y.Z-nightly.YYYYMMDD.N`  | `nightly` | prerelease, `nightly.yml` | Installs on the nightly channel                     |
| `X.Y.Z-<other>` (`-beta.1`) | `latest`  | prerelease, not latest    | Nobody automatically; people download the installer |

Stable installs only look at the release GitHub marks as latest, so a prerelease never reaches
them. Nightly installs find the newest nightly tag through `releases.atom`. Nightlies are not
scheduled; tag one by hand when you want one.

## Code signing (optional)

Without signing secrets the workflow builds an unsigned installer and says so in a warning.
SmartScreen warns when people run an unsigned installer; updates still install.

To sign with Azure Trusted Signing, add all of these repository secrets for an Entra service
principal with Trusted Signing permissions: `AZURE_TENANT_ID`, `AZURE_CLIENT_ID`,
`AZURE_CLIENT_SECRET`, `AZURE_TRUSTED_SIGNING_ENDPOINT`, `AZURE_TRUSTED_SIGNING_ACCOUNT_NAME`,
`AZURE_TRUSTED_SIGNING_CERTIFICATE_PROFILE_NAME` and `AZURE_TRUSTED_SIGNING_PUBLISHER_NAME`. With
all seven set, the build passes `--signed`.

## How installs update

The build writes `resources/app-update.yml` into the app with the GitHub feed of the repository
that built it: `DEVBENCH_DESKTOP_UPDATE_REPOSITORY`, else `GITHUB_REPOSITORY`, else
`MosesCommitsFraud/DevBench` (`resolveGitHubPublishConfig` in `scripts/build-desktop-artifact.ts`).
The app checks that feed, offers the update, downloads the installer (only the changed blocks
when it can) and installs it on restart. An administrator policy can point installs at a mirror
instead (`apps/desktop/src/updates/DesktopUpdatePolicy.ts`).

## Building and testing locally

The prerequisites are in
[00_development.md](./00_development.md#windows-installer-prerequisites). Build an unsigned
installer the way the workflow does:

```sh
node scripts/update-release-package-versions.ts 0.5.0
pnpm exec node scripts/build-desktop-artifact.ts --platform win --target nsis --arch x64 --build-version 0.5.0 --keep-stage
git checkout -- apps/desktop/package.json apps/server/package.json apps/web/package.json packages/contracts/package.json
```

`release/` then holds the installer, its blockmap and `latest.yml`. `--keep-stage` keeps the
staging folder (the log names it); its `dist/win-unpacked/resources/app-update.yml` shows the
feed the build points at. With `DEVBENCH_DESKTOP_REUSE_RESOURCE_MONITOR=true` the build skips the
Rust build and its Visual Studio check, and uses the resource monitor already in
`native/resource-monitor/target/<rust target>/release`.

To try an update without publishing anything:

1. Build and install an older version, for example `0.5.0` as above.
2. Build a newer one into another folder: add `--build-version 0.5.1 --output-dir release-next`.
3. Serve it: `DEVBENCH_DESKTOP_MOCK_UPDATE_SERVER_ROOT=../release-next pnpm start:mock-update-server`
   (port 3000, or `DEVBENCH_DESKTOP_MOCK_UPDATE_SERVER_PORT`).
4. Start the installed app with `DEVBENCH_DESKTOP_MOCK_UPDATES=true`. It reads the feed from
   `http://localhost:3000` instead of GitHub and offers `0.5.1`.

Builds with `--mock-updates` bake that local feed into the app and write to `release-mock/`.

## Tauri desktop app (not wired into the workflow yet)

The [Tauri shell](../internals/18_tauri-desktop.md) in `apps/desktop-tauri` will replace the
Electron app. The workflow above still builds the Electron installer. A Tauri release needs:

- **Version.** Above every existing `v*` tag, and above `v0.4.2` in particular. The releases
  `v0.2.0` to `v0.4.2` came from an earlier Tauri app with the same identifier
  (`io.github.devbench.desktop`) and updater key, so a Tauri release of this app updates those
  installs. The installer keeps that app's product name `DevBench` and binary name `devbench`,
  so it installs over it. The version comes from `apps/desktop-tauri/package.json` or
  `DEVBENCH_TAURI_BUILD_VERSION`.
- **Signing key.** Updates are verified against the public key in
  `apps/desktop-tauri/src-tauri/tauri.conf.json`. The workflow needs the matching private key as
  the repository secret `TAURI_SIGNING_PRIVATE_KEY` (and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` if it
  has one). Never commit the private key. Without the secret, `vp run build:tauri` builds an
  installer without updater artifacts.
- **Build.** On `windows-latest`: `vp run build:tauri`. It builds the server runtime that the CLI
  archive ships and the NSIS installer with `createUpdaterArtifacts`, which writes
  `DevBench_<version>_x64-setup.exe` and its `.sig` under
  `apps/desktop-tauri/src-tauri/target/release/bundle/nsis`.
- **Manifest.** Installs read
  `https://github.com/MosesCommitsFraud/DevBench/releases/latest/download/latest.json`. The
  publish job writes `latest.json` with `version`, `notes`, `pub_date` and
  `platforms["windows-x86_64"] = { "signature": <contents of the .sig>, "url": <installer asset
  URL> }` and attaches it with the installer. As with `latest.yml`, it must be attached before
  the release is published, and installs only see the release GitHub marks as latest.
- **Switching over.** Electron installs read `latest.yml` and Tauri installs read `latest.json`.
  While both apps exist, a release can carry both manifests; once the Electron app is removed,
  its build and `latest.yml` leave the workflow.

## Not covered yet

- **macOS and Linux.** Each is another `desktop` matrix entry. macOS needs the Apple signing and
  notarization secrets to be installable; Linux needs `libsecret-1-dev` on the runner.
- **Windows arm64.** Both Windows builds write `latest.yml`, so their manifests have to be renamed
  per arch and merged with `scripts/merge-release-update-manifests.ts`.
- **CLI archives.** Remote servers update by downloading `devbench-<version>-<platform>` archives
  and `SHA256SUMS` from the release (`packages/shared/src/cliRelease.ts`). The workflow does not
  build them yet, so remote servers cannot follow a release on their own, and the Windows
  installer does not embed the Linux CLI archive for WSL (`--wsl-runtime`).
