# Development

## First checkout

Install [Vite+](https://viteplus.dev/guide/) (`vp` provides the pinned Node version from `package.json`):

```sh
curl -fsSL https://vite.plus | bash
# Windows PowerShell: irm https://vite.plus/ps1 | iex
```

On Windows, clone with long paths enabled so `.repos/` checks out cleanly:

```powershell
git clone -c core.longpaths=true https://github.com/MosesCommitsFraud/DevBench.git
```

From the repository root:

```sh
vp i
vp run dev
```

Open the pairing URL printed by the dev runner (the bare origin does not authenticate a new browser). Prefer a container? See [Dev container](./01_devcontainer.md).

## Running dev servers

- `vp run dev` (server + web), `vp run dev:desktop` (Electron), `vp run dev:tauri` (Tauri shell, see below), `vp run dev:server`, `vp run dev:web`.
- Pass flags directly after the task name (e.g. `vp run dev --home-dir /tmp/devbench-dev`, `--browser`).
- **State and ports:** Linked worktrees default to `<worktree>/.devbench/userdata` (outranking `DEVBENCH_HOME`) and seed on first start from a read-only snapshot of `~/.devbench/userdata/statev2.sqlite` when it is at most 500 MiB (`--no-seed` or `DEVBENCH_DEV_SEED=0` skips; `vp run migrate-dev-db` refreshes manually). Plain clones and the main checkout default to `~/.devbench/dev`. Never point a dev server at `~/.devbench/userdata`. Read actual ports from `[dev-runner]` output (`DEVBENCH_PORT_OFFSET` / `DEVBENCH_DEV_INSTANCE` override).
- **Resource monitor:** First start builds `native/resource-monitor` via Cargo when missing; without Rust, dev starts without per-process CPU and memory readings.
- **Sharing:** `vp run dev --share` exposes the web port over Tailscale and prints a pairing URL. Add `--built` to serve `apps/web/dist` via `vp build --watch` (no HMR, faster over slow links). Never set `VITE_HTTP_URL` or `VITE_WS_URL` in dev—Vite proxies `/api` and `/ws` single-origin.
- **Startup profiling:** `vp run profile:startup` captures the first 20 s of Node processes under `.devbench/startup-profiles/<timestamp>`.

### Replay provider

`vp run dev` registers `Replay (dev)` ([dev-replay-agent.ts](../../apps/server/scripts/dev-replay-agent.ts)), a local ACP agent that streams recorded transcripts without calling a paid model. Add scenarios under `SCENARIOS` pointing at a generic ACP fixture (`registry_transcript.ndjson`) or a file in `apps/server/scripts/dev-replay`.

### Reusable dev credential

Only use this on a hostname where you trust every service (browsers share cookies across ports on the same hostname). Generate one secret once and put it in the main checkout's gitignored `.env` (which `devbench.json` links into worktrees):

```sh
openssl rand -hex 32
# Add to .env: DEVBENCH_DEV_AUTH_TOKEN=<value>
```

Restart `vp run dev --share` and open its printed pairing URL once per browser profile. Never commit or publish the token or startup URLs. Desktop and non-dev servers ignore it; see [environment auth](../internals/04_environment-auth.md#reusable-dev-credential).

## Checks

- `vp run check:changed` — CI's fast checks for your branch (format, lint, knip, affected typechecks, nearby tests, and React Compiler coverage).
- Focused iteration: `vp test run <files>`, `vp lint <files>`, `vp run --filter <pkg> typecheck`, `vp run knip:check`.
- `apps/web` uses real Chromium (`*.browser.test.{ts,tsx}`) for DOM/React tests (no jsdom) and Node for `*.test.ts`.
- Typechecking uses `effect-tsgo tsrs --noEmit` (`@effect/tsgo`), not `typescript`. On Windows, open the workspace through WSL for VS Code's `.vscode/tsdk/tsgo`.

## Tauri desktop shell

`vp run dev:tauri` builds the bridge, starts the web app's Vite server on `127.0.0.1:5743` (or the
next free port) and runs `tauri dev`. The shell starts the server from source with the `node` on
your `PATH` and stops it when the window closes. It needs Rust and the Windows build tools listed
under [Windows installer prerequisites](#windows-installer-prerequisites).

- **State:** like the Electron dev shell, it keeps state in `~/.devbench/dev`, or in
  `$DEVBENCH_HOME/userdata` when `DEVBENCH_HOME` is set. Point `DEVBENCH_HOME` at a folder in your
  worktree (for example `.devbench/tauri-home`, which git ignores) to keep worktrees apart.
- **WSL backend:** it installs the Linux runtime from `apps/desktop-tauri/resources/wsl-runtime.tar.gz`
  when a `pnpm build:tauri` left one there, else it runs the mounted `apps/server/dist` with the
  distro's Node. Set `DEVBENCH_WSL_HOME` to a temporary Linux path to keep its state out of the
  distro's `~/.devbench`.
- **Inspecting the page:** WebView2 takes Chromium flags from the environment:
  `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9333` lets DevTools or
  Playwright's `connectOverCDP` attach.
- **Installer:** `vp run build:tauri` (Windows x64) builds the server's single-executable runtime
  and the NSIS installer under `apps/desktop-tauri/src-tauri/target/release/bundle/nsis`. It
  bundles the WSL backend's Linux runtime from `DEVBENCH_DESKTOP_WSL_RUNTIME`, a Linux x64 CLI
  archive built on Linux (`scripts/build-cli-archive.ts --platform linux --without-client`, as in the release
  workflow); `DEVBENCH_TAURI_WITHOUT_WSL=1` builds without it.
  `DEVBENCH_TAURI_BUILD_VERSION` sets the version, and `DEVBENCH_TAURI_BUILD_CONFIG` names one
  more Tauri config file to merge (the [release runbook](./03_release.md) uses it for code
  signing and a local update feed). How it fits together:
  [Tauri desktop shell](../internals/18_tauri-desktop.md).

## Desktop artifacts

Unsigned local builds write to `release/`:

```sh
vp run dist:desktop:dmg
vp run dist:desktop:linux
vp run dist:desktop:win
# Linux ARM64: vp run dist:desktop:artifact --platform linux --target AppImage --arch arm64
```

Run `vp run dist:desktop:artifact --help` for `--arch`, `--signed`, and `--keep-stage`.

### Linux AppImage prerequisites

Build on Linux (the browser-secret helper links against `libsecret`). Install Rust stable (`rustup`), C/C++ build tools, `libsecret` dev headers, `pkg-config`, ImageMagick, and Electron runtime libs (`gtk3`, `nss`, `alsa`, `gbm`):

```sh
# Ubuntu 24.04 / Debian 13 (on 22.04/Debian 12 use libgtk-3-0 and libasound2)
sudo apt-get install build-essential libsecret-1-dev pkg-config imagemagick libgtk-3-0t64 libnss3 libasound2t64 libgbm1

# Fedora
sudo dnf install gcc gcc-c++ make libsecret-devel pkgconf-pkg-config ImageMagick gtk3 nss alsa-lib mesa-libgbm

# Arch
sudo pacman -S base-devel libsecret pkgconf imagemagick gtk3 nss alsa-lib mesa
```

### macOS DMG prerequisites

Install Xcode Command Line Tools (`xcode-select --install`) and Rust. For cross-arch/universal builds:

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
```

### Windows installer prerequisites

Install Rust, Python 3, and Visual Studio Build Tools (**Desktop development with C++**, Windows SDK, MSVC build tools, Spectre-mitigated libraries), then add the Rust target:

```powershell
rustup target add x86_64-pc-windows-msvc   # or aarch64-pc-windows-msvc
```

WSL support also requires passing the Linux CLI archive (`devbench-<version>-linux-x64.tar.gz`) via `--wsl-runtime`. For releasing and signing, see [release](./03_release.md).
