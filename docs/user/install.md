# Install DevBench

DevBench runs coding agents on your computer (or server) and lets you control them from the desktop app or web app. Install DevBench on the machine where your agents will run first.

## Requirements

You need at least one installed, authenticated coding agent (provider) before starting a thread. You can launch DevBench first and set up providers from the [Welcome page](./welcome-page.md) or **Settings → Providers**.

## Command line

Install the `devbench` command to `~/.local/bin`:

```bash
# macOS / Linux
curl -fsSL https://raw.githubusercontent.com/MosesCommitsFraud/DevBench/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/MosesCommitsFraud/DevBench/main/scripts/install.ps1 | iex
```

Set `DEVBENCH_CHANNEL=nightly` for nightly builds or `DEVBENCH_VERSION=<ver>` to pin a version.

| Task                          | Command                                                                       |
| ----------------------------- | ----------------------------------------------------------------------------- |
| Start server and open web app | `devbench` (or `devbench ./my-project`)                                       |
| Start server without browser  | `devbench serve`                                                              |
| Set up remote access          | `devbench up` ([Remote access](./remote-access.md))                           |
| Run in the background         | `devbench service install` ([Background service](./background-service.md))    |
| Update                        | `devbench update`                                                             |
| Reclaim database space        | `devbench doctor` ([Details](./background-service.md#reclaim-database-space)) |
| Uninstall                     | `devbench uninstall`                                                          |

If `devbench` reports a server is already running, connect with `devbench pair` or pass a separate `--base-dir`. Run `devbench --help` for all commands.

### Intel Macs

There is no standalone `devbench` binary for Intel Macs—use the desktop app, or build a server from source with `vp` ([development runbook](../operations/00_development.md#first-checkout)):

```bash
git clone https://github.com/MosesCommitsFraud/DevBench
cd DevBench && vp i && vp run build:desktop
node apps/server/dist/bin.mjs
```

## Desktop app

Download from [GitHub Releases](https://github.com/MosesCommitsFraud/DevBench/releases): `.dmg` (macOS), `.exe` installer (Windows), `.AppImage` and `.deb` (Linux).

- **Linux**: Make the downloaded `.AppImage` executable (`chmod +x`) and run it (x86_64 and ARM64). Install a `.deb` with `sudo apt install ./<file>.deb`; it self-updates with a password prompt.

### The `devbench` command

The desktop app bundles `devbench` and sets it up on first launch (manage anytime under **Settings → About → devbench command**). Use **Add to PATH** if needed, then open a new terminal.

- **Open a folder in the running desktop app**: Run `devbench app` (or `devbench app ../my-project`) from a terminal, or drag folders from your file manager onto the desktop sidebar.

### Windows Subsystem for Linux

The Windows desktop app can run a second local environment inside WSL: turn on the WSL backend in **Settings → Sharing & access** and pick a distro. The app installs its Linux runtime into the distro (under `~/.devbench`) and starts it next to the Windows one; install the provider CLIs inside the distro.

- **WSL only**: run the local environment only inside WSL, without a Windows server. Turning it on or off restarts the app. If the distro cannot run DevBench, the app says why and opens on Windows instead; turn the WSL backend on again once the distro is fixed.
- A server you start yourself in a distro (`devbench serve`) is added under **Settings → Environments** with a pairing link from `devbench pair`.

## Providers

Open **Settings → Providers** (web or desktop), select the environment, and enable the providers you use. Installation and sign-in always happen on the **environment's machine**.

| Provider         | Install and authenticate                                                                                                 | Guide                                     |
| ---------------- | ------------------------------------------------------------------------------------------------------------------------ | ----------------------------------------- |
| **Codex**        | Connect with ChatGPT in Settings, or install [Codex CLI](https://developers.openai.com/codex/cli) and run `codex login`. | [Codex](./providers-codex.md)             |
| **Claude**       | Install [Claude Code](https://claude.com/product/claude-code) and run `claude auth login`.                               | [Claude](./providers-claude.md)           |
| **Grok Build**   | Enable Grok Build and sign in in Settings, or set `CURSOR_API_KEY`.                                                      | [Grok Build](./providers-grok.md)         |
| **Antigravity**  | Install managed runtime and sign in with Google in Settings.                                                             | [Antigravity](./providers-antigravity.md) |
| **OpenCode**     | Install [OpenCode](https://opencode.ai) and run `opencode auth login`.                                                   | [OpenCode](./providers-opencode.md)       |
| **Kiro**         | Install [Kiro CLI](https://kiro.dev/docs/cli/) and run `kiro-cli login`.                                                 | [Kiro](./providers-kiro.md)               |
| **Pi**           | Install [Pi](./providers-pi.md) (Node.js 22.19+) and run `pi` → `/login`.                                                | [Pi](./providers-pi.md)                   |
| **Muse Code**    | Install [Muse Code](https://dev.meta.ai/docs/muse-code) and run `muse login`.                                            | [Muse Code](./providers-muse.md)          |
| **fx**           | Install [fx](https://fx.sh) and run `fx login`.                                                                          | [fx](./providers-fx.md)                   |
| **ACP Registry** | Add GitHub Copilot and other agents in **Settings → Providers → Add provider → Show more**.                              | [ACP](./providers-acp.md)                 |

- **Binary path**: If a CLI isn't on the server's `PATH` (common with version managers), set **Binary path** in the provider's settings.
- **Updates**: Click **Update now** on outdated provider cards (supports Homebrew, mise `latest`, npm/pnpm/Yarn/Bun/Volta/Vite+, or the CLI's own updater; update Nix, Chocolatey, or pinned mise installs manually).
- **Multiple instances**: Add extra provider instances for separate accounts, API keys, or custom endpoints (mark secret env vars as sensitive).

### Provider check timeouts

If a working CLI times out during DevBench's readiness check, increase its probe deadline (in milliseconds) in the server's environment (or systemd override / `service.env`) and restart:

```bash
DEVBENCH_CODEX_PROBE_TIMEOUT_MS=60000 DEVBENCH_CLAUDE_PROBE_TIMEOUT_MS=60000 devbench serve
```

| Provider     | Environment variable                     |
| ------------ | ---------------------------------------- |
| Codex        | `DEVBENCH_CODEX_PROBE_TIMEOUT_MS`        |
| Claude       | `DEVBENCH_CLAUDE_PROBE_TIMEOUT_MS`       |
| Grok Build   | `DEVBENCH_CURSOR_PROBE_TIMEOUT_MS`       |
| Antigravity  | `DEVBENCH_ANTIGRAVITY_PROBE_TIMEOUT_MS`  |
| Kiro         | `DEVBENCH_KIRO_PROBE_TIMEOUT_MS`         |
| fx           | `DEVBENCH_FX_PROBE_TIMEOUT_MS`           |
| Pi           | `DEVBENCH_PI_PROBE_TIMEOUT_MS`           |
| Muse Code    | `DEVBENCH_MUSE_PROBE_TIMEOUT_MS`         |
| OpenCode     | `DEVBENCH_OPENCODE_PROBE_TIMEOUT_MS`     |
| ACP Registry | `DEVBENCH_ACP_REGISTRY_PROBE_TIMEOUT_MS` |

## Next steps

- [User guide index](./README.md): overview of how DevBench works.
- [Working with threads](./thread-sidebar.md): start tasks and organize parallel work.
- [Permission modes](./permission-modes.md): control when agents ask before acting.
- [Remote access](./remote-access.md): connect from another device.
- [Updating DevBench](./updating.md): keep apps, servers, and providers up to date.
