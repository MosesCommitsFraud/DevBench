# Release Runbook

Releases are GitHub releases of this repository, built and published by
`.github/workflows/release.yml`. Installed desktop apps update from them through the Tauri
updater. Today the workflow builds the Windows x64 installer of the
[desktop app](../internals/18_desktop.md) (`apps/desktop`) and the Linux x64 and macOS arm64
CLI archives that remote servers (SSH environments, `scripts/install.sh`, `devbench update`)
install and update from.

## Before the first release

The workflow signs every update with the updater key of the earlier DevBench app, whose
releases `v0.2.0` to `v0.4.2` are on GitHub. Installs verify updates against its public key in
`apps/desktop/src-tauri/tauri.conf.json` (key ID `ECF0433AAB1543B4`).

| Repository secret                    | Needed                                                |
| ------------------------------------ | ----------------------------------------------------- |
| `TAURI_SIGNING_PRIVATE_KEY`          | Always. The private key, the content of the key file. |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Only if the key has a password.                       |

These are the names the earlier app's release workflow used, so a repository that released
that app already has them (`gh secret list`). The key file is `~/.tauri/devbench.key` on the
machine that set up those releases. To set the secret again:

```sh
gh secret set TAURI_SIGNING_PRIVATE_KEY -R MosesCommitsFraud/DevBench < ~/.tauri/devbench.key
```

The workflow strips a BOM and line breaks that copying the key out of PowerShell adds. Never
commit the key. If it is lost, installs cannot accept another update: generate a new pair
(`pnpm --filter @devbench/desktop tauri signer generate -w ~/.tauri/devbench.key`), put the
public key into `tauri.conf.json`, and every install has to be reinstalled by hand once.

Without `TAURI_SIGNING_PRIVATE_KEY` a release fails in its first step, before building: a
release without update signatures would leave installs unable to update.

## Cutting a release

1. Pick the version. It must be above every stable `v*` tag (today `v0.4.2`), or the updater
   does not treat it as an update; the workflow refuses it. Plain `X.Y.Z` is a stable release.
2. Optionally make a dry run: run **Release** from the Actions tab with the version and **dry
   run** checked. It builds and checks everything and keeps the installer, its `.sig` and
   `latest.json` as the run's `desktop-windows-x64` artifact and the CLI archives as
   `cli-linux-x64` and `cli-darwin-arm64`, without a tag or a release.
3. Tag the commit and push the tag:

   ```sh
   git tag v0.5.0 <commit>
   git push origin v0.5.0
   ```

   Or run **Release** on the branch to release, with `version` set (for example `0.5.0`). It
   builds the branch's head commit and creates the tag with the release. It refuses a version
   whose tag already exists on another commit.

4. Watch the run. When it finishes, the release is published and installs find it on their next
   update check.

Nothing is committed back. `scripts/update-release-package-versions.ts` writes the version into
the releasable `package.json` files inside the build only, and the tag is the source of truth.
The desktop app takes its version from `apps/desktop/package.json` (`"version":
"../package.json"` in `tauri.conf.json`); the crate's own version in `Cargo.toml` stays `0.0.0`
and is not used.

To retract a release, delete it with its tag (`gh release delete v0.5.0 --cleanup-tag`). Installs
that already updated keep that version. Check which release GitHub marks latest afterwards
(`gh release edit <tag> --latest` moves it): installs read that release's `latest.json`.

## What the workflow does

- **Resolve version** reads the version from the tag or the input, decides whether it is a
  prerelease (see below), refuses a tag on another commit and a version that is not above every
  stable tag.
- **CLI Linux x64** runs on `ubuntu-24.04` (only a Linux host can bundle libatomic and set the
  executable's RUNPATH with patchelf) and builds the executable once, then two archives with the
  same name, `devbench-<version>-linux-x64.tar.gz`, kept apart as two artifacts:
  - `wsl-runtime-linux-x64`, built `--without-client`, the runtime the app installs into WSL
    distros. The app's own server serves the page there, and the web client would double its
    share of the installer.
  - `cli-linux-x64`, with the web client (`vp run --filter devbench build`), the release asset.
    A remote server serves the web app to browsers, so it needs the client.
    `.github/scripts/check-cli-archive.sh` unpacks it and checks that it has the client and that
    the executable runs and reports the release version.
- **CLI macOS arm64** runs on `macos-15` (Apple silicon) and builds and checks
  `devbench-<version>-darwin-arm64.tar.gz` the same way, as `cli-darwin-arm64`. Its binaries are
  signed ad hoc: Apple silicon runs only signed code, and curl, wget and Node's fetch set no
  quarantine flag, so Gatekeeper never asks the download for a Developer ID. The same archive
  downloaded with a browser is quarantined and blocked.
- **Desktop Windows x64** runs on `windows-latest` and hands that archive to the build as
  `DEVBENCH_DESKTOP_WSL_RUNTIME`. It stops at once without the signing key
  (unless it is a dry run), writes the version into the `package.json` files, prepares code
  signing if configured (see below), and runs `pnpm build:tauri` (the same as `pnpm build:desktop`), which builds the server runtime
  and the NSIS installer and signs it for the updater.
  `.github/scripts/tauri-update-manifest.mjs` then checks that the `.sig` verifies against the
  public key in `tauri.conf.json` (a wrong key in the secret fails here, not on every install)
  and that the app's feed is this repository's, and writes `latest.json`. Three files ship:
  - `DevBench_<version>_x64-setup.exe`, the installer,
  - `DevBench_<version>_x64-setup.exe.sig`, its updater signature,
  - `latest.json`, the feed:

    ```json
    {
      "version": "0.5.0",
      "notes": "- feat: ...",
      "pub_date": "2026-12-01T12:00:00.000Z",
      "platforms": {
        "windows-x86_64": {
          "signature": "<content of the .sig>",
          "url": "https://github.com/MosesCommitsFraud/DevBench/releases/download/v0.5.0/DevBench_0.5.0_x64-setup.exe"
        },
        "windows-x86_64-nsis": { "...": "the same" }
      }
    }
    ```

- **Publish GitHub release** creates the release as a draft with GitHub's generated notes,
  writes `latest.json` again with those notes (without authors and links, as the app lists
  them), attaches the files and only then publishes it, marked latest for stable versions. So
  the feed never offers a release without its installer. Next to the installer files it attaches
  the CLI archives and `SHA256SUMS`, written with `sha256sum` (`<hash>  <file>`), which SSH
  environments, `install.sh` and `devbench update` look the archive up in. A rerun after a
  failed upload finishes the existing draft. A published release is never changed. A dry run skips this job.

## Prereleases and nightlies

The app follows one of two update tracks, picked under Settings > About > Update track. Stable
reads `https://github.com/MosesCommitsFraud/DevBench/releases/latest/download/latest.json`, which
GitHub resolves to the release marked latest; prereleases are never marked latest. Nightly reads
`https://github.com/MosesCommitsFraud/DevBench/releases/download/nightly-feed/nightly.json`, a
file on the fixed `nightly-feed` prerelease that every nightly replaces:

| Version                         | GitHub release           | Who gets it                                           |
| ------------------------------- | ------------------------ | ----------------------------------------------------- |
| `X.Y.Z`                         | published, marked latest | Every install on the Stable track                     |
| `X.Y.Z-nightly.YYYYMMDD.N`      | prerelease, not latest   | Installs on the Nightly track, through `nightly.json` |
| Other `X.Y.Z-<pre>` (`-beta.1`) | prerelease, not latest   | Nobody automatically; people download the installer   |

Each track offers only its own builds, and only newer ones, except right after a switch: the
switch names the release whose database it checked, and the app may then install an older build
of the new track down to that release (a Nightly going back to the last Stable). A build on one
track with the other one saved and no switch says so instead of updating.

The publish job writes `nightly.json` only after the nightly's own release is published, from that
release's `latest.json`, and never replaces a newer nightly with an older one (a rerun). It
creates the `nightly-feed` release the first time. Nightlies are not scheduled; tag one by hand,
for example `v0.6.0-nightly.20261201.1`. To take a nightly back, delete its release and upload the
previous nightly's `latest.json` as `nightly.json` to `nightly-feed`
(`gh release upload nightly-feed nightly.json --clobber`). Never mark `nightly-feed` latest.

## Code signing (optional)

Without signing secrets the workflow builds an unsigned installer and says so in a warning.
SmartScreen warns when people run an unsigned installer; updates still install.

To sign with Azure Trusted Signing (Artifact Signing), add these repository secrets for an Entra
service principal with signing permissions: `AZURE_TENANT_ID`, `AZURE_CLIENT_ID`,
`AZURE_CLIENT_SECRET`, `AZURE_TRUSTED_SIGNING_ENDPOINT`, `AZURE_TRUSTED_SIGNING_ACCOUNT_NAME` and
`AZURE_TRUSTED_SIGNING_CERTIFICATE_PROFILE_NAME`. With all six set, the workflow installs
`artifact-signing-cli` and hands Tauri a `signCommand` through `DEVBENCH_TAURI_BUILD_CONFIG`;
Tauri signs the app's executable and the installer before it writes the updater signature. The
server runtime inside the app (`resources/server/devbench.exe`) is not signed by it. This path
has not run in CI yet; check the first signed release's installer properties.

## How installs update

- **Installs** check their track's feed on start and from Settings, compare versions
  (only a higher one counts, except right after a track switch), download the installer, verify it against the public key, run it
  (`installMode: passive`) and restart. Development builds do not check.
- **Installs of the earlier app** (`v0.2.0` to `v0.4.2`) have the same identifier
  (`io.github.devbench.desktop`), product name, binary name, updater key and feed, so they find
  the first release of this app like any update. NSIS installs take `windows-x86_64-nsis` and the new
  installer replaces the app in the same per-user folder. MSI installs find no `-msi` entry,
  take `windows-x86_64`, and end up with the new app installed per user next to the old
  per-machine one; uninstall the old one under Settings > Apps. macOS and Linux installs find no
  entry for their platform and are not offered the update until those builds exist.

## Building and testing locally

The prerequisites are in
[00_development.md](./00_development.md#windows-prerequisites). Build the way the
workflow does, with the real key. `pnpm build:tauri` also needs the WSL runtime: a Linux x64 CLI
archive in `DEVBENCH_DESKTOP_WSL_RUNTIME` (for example the `wsl-runtime-linux-x64` artifact of a
dry run), or `DEVBENCH_TAURI_WITHOUT_WSL=1` for an installer whose WSL backend cannot start:

```sh
node scripts/update-release-package-versions.ts 0.5.0
TAURI_SIGNING_PRIVATE_KEY="$(cat ~/.tauri/devbench.key)" TAURI_SIGNING_PRIVATE_KEY_PASSWORD= pnpm build:tauri
node .github/scripts/tauri-update-manifest.mjs --dir apps/desktop/src-tauri/target/release/bundle/nsis \
  --version 0.5.0 --repository MosesCommitsFraud/DevBench
git checkout -- apps/server/package.json apps/desktop/package.json apps/web/package.json packages/contracts/package.json
```

The installer, its `.sig` and `latest.json` are then in
`apps/desktop/src-tauri/target/release/bundle/nsis`. Without the real key, sign with a
throwaway pair kept outside the repository and pass its public key to the manifest script with
`--pubkey "$(cat <dir>/test.key.pub)"`; without `--pubkey` it fails, because the app trusts only
the real key.

To try an update without publishing anything:

1. Make a throwaway key pair outside the repository:
   `pnpm --filter @devbench/desktop tauri signer generate --ci -w <dir>/test.key`.
2. Write `<dir>/test-feed.json`, which points the app at a local feed and trusts the test key:

   ```json
   {
     "plugins": {
       "updater": {
         "pubkey": "<content of test.key.pub>",
         "endpoints": ["http://127.0.0.1:8123/latest.json"],
         "dangerousInsecureTransportProtocol": true
       }
     }
   }
   ```

3. Build `0.5.0` with it and install it:

   ```sh
   export DEVBENCH_TAURI_BUILD_CONFIG=<dir>/test-feed.json TAURI_SIGNING_PRIVATE_KEY="$(cat <dir>/test.key)" TAURI_SIGNING_PRIVATE_KEY_PASSWORD=
   DEVBENCH_TAURI_BUILD_VERSION=0.5.0 pnpm build:tauri
   ```

4. Build `0.5.1` the same way, copy its installer and `.sig` into `<dir>/feed`, write the feed
   and serve it:

   ```sh
   node .github/scripts/tauri-update-manifest.mjs --dir <dir>/feed --version 0.5.1 \
     --pubkey "$(cat <dir>/test.key.pub)" --download-url-base http://127.0.0.1:8123
   python -m http.server 8123 --bind 127.0.0.1 --directory <dir>/feed
   ```

5. Start the installed `0.5.0`. It offers `0.5.1`, installs it and restarts. On the Nightly
   track the app reads `nightly.json` next to `latest.json` in the same folder; copy the feed of a
   `-nightly.` build there under that name to try a track switch. The test builds
   trust only the test key, so reinstall a release build afterwards.

`DEVBENCH_TAURI_BUILD_VERSION` sets only the app's version; the server inside reports the
version in its `package.json`, which is enough for this test.

## Not covered yet

- **macOS and Linux.** `pnpm build:tauri` builds Windows x64 only. Each platform is another
  build job whose entries (`darwin-aarch64`, `darwin-x86_64`, `linux-x86_64`) go into the same
  `latest.json`; the manifest script writes the Windows entries only. macOS needs the Apple
  signing and notarization secrets to be installable; Linux needs the WebKitGTK packages on the
  runner, and the shell's Linux code paths are not built in CI yet.
- **Windows arm64.** Another installer and a `windows-aarch64` entry.
- **CLI archives for other platforms.** Only `linux-x64` and `darwin-arm64` are published. SSH
  environments, `install.sh` and `devbench update` also know `linux-arm64`
  (`packages/shared/src/cliRelease.ts`), and `devbench update` on Windows `win32-x64` and
  `win32-arm64`; those hosts find no archive and fail to download it. Each is another job that
  uploads a `cli-<platform>` artifact, which the publish job adds to `SHA256SUMS`: `linux-arm64`
  must build natively on an arm64 runner (`build-exe` without `--target`), and Windows archives
  are signed like the installer. Intel Macs get no archive at all (Node single executables crash
  there).
- **Developer ID for the macOS CLI.** `build-cli-archive.ts` signs with
  `DEVBENCH_CLI_MAC_SIGN_IDENTITY` and notarizes with `APPLE_API_KEY*` when they are set; the
  workflow sets neither and has no keychain step for the certificate, so the archive is signed ad
  hoc.
