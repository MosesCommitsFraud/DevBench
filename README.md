<p align="center">
  <img src="assets/brand/app-icon.svg" width="96" height="96" alt="DevBench">
</p>

<h1 align="center">DevBench</h1>

<p align="center">A desktop workbench for coding agents.</p>

DevBench runs Claude Code, Codex and other coding agents side by side and keeps the whole loop of a
change in one window: threads with your agents, worktrees and diffs, issues, pull requests and
their CI checks, and the machines your agents work on.

- **Agents:** Claude Code, Codex, Cursor, OpenCode and more, with your own subscriptions.
- **Git:** worktrees per thread, checkpoints per turn, diffs, commits and pull requests.
- **Issues and pull requests:** browse, open and review them without leaving the app; hand a
  failing check to an agent.
- **Remote:** run the server on another machine and use it from your desktop or a browser over
  your LAN, Tailscale or SSH.
- **You stay the author:** DevBench never adds an agent as author or co-author of your commits
  and pull requests.

## Install

Download the latest installer from the
[releases](https://github.com/MosesCommitsFraud/DevBench/releases). DevBench updates itself from
there.

## Develop

You need Node 26 and pnpm 12.

```sh
pnpm install
pnpm dev:desktop   # desktop app with hot reload
pnpm dev           # server + web UI in the browser
pnpm typecheck
pnpm test
```

Architecture and conventions: [AGENTS.md](AGENTS.md) and [docs/](docs/README.md).

## License

MIT, see [LICENSE](LICENSE).
