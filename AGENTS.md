# DevBench

DevBench is a desktop workbench for coding agents. A Node WebSocket server (`apps/server`) wraps
provider CLIs and agents (Claude Code, Codex, Cursor, OpenCode, and others) and serves the React UI
(`apps/web`) to the desktop app and to browsers on your other machines.

Besides chatting with agents, DevBench is the place to run the whole loop of a change: issues,
worktrees, diffs, pull requests, CI checks, and machines (a Linux server and its VMs) that agents
can work on.

## Principles

1. **The user is the only author.** No agent ever appears as an author or co-author: no
   `Co-authored-by` trailers for agents, no "Generated with" lines, in commits, pull requests,
   issues or release notes. This holds for this repository and for every git feature DevBench
   offers its users. CI checks it (`.github/scripts/check-attribution.mjs`).
2. **Nothing personal in the repository.** No IP or MAC addresses, host names, user paths or
   secrets. Everything machine-specific comes from settings, so anyone can use DevBench.
3. **Performance.** Watch what goes over the WebSocket, avoid continuously repainting animations,
   keep long lists virtualized.
4. **Remote ready.** The UI talks to its server over WebSocket. Features must work when the server
   runs on another machine (LAN, Tailscale, SSH environments).
5. **Simple systems.** Do not keep complexity just because it exists, and do not add machinery
   because it looks impressive. Find the real constraint and the smallest model that makes the
   correct behavior unsurprising.

## Terminology

- **you** = the agent reading this file. **user** = the person driving coding agents in DevBench.
  **agent** = a coding agent running inside DevBench.
- Domain terms (environment, project, thread, turn, provider, checkpoint, ...):
  [00_glossary.md](docs/internals/00_glossary.md).

## The three ways to hurt yourself

1. **Killing by pattern.** Never kill processes found by matching a name, path or worktree string.
   Your own agent process has this worktree's path in its command line, and the machine runs other
   dev servers. Kill only a PID you captured at spawn, or the owner of your own port after
   confirming it runs from your worktree.
2. **Writing to the live install.** `~/.devbench/userdata` is the user's real DevBench database.
   Reading or copying from it is fine. Never start a server against it, never open it read-write,
   never clean it up.
3. **Baking in origins.** Never set `VITE_HTTP_URL` or `VITE_WS_URL` for dev. Dev is single-origin
   and Vite proxies `/api`, `/ws`, `/oauth` and `/.well-known`.

## Hit every surface

A change that works on the path you tested and is missing everywhere else is the most common
defect. Before calling frontend work done, walk this list:

- **Entry points.** Chat view, Settings, command palette, keybindings, context menus.
- **Clients.** Web and desktop. Shared logic lives in `packages/client-runtime`.
- **Providers.** Every provider adapter needs a decision, even if it is "not supported here".
- **Agents.** Capabilities a user triggers should be service methods reachable by MCP tools and
  workflows, not inline handler code.
- **Contracts.** Wire changes go in `packages/contracts`.
- **Reverse states.** Every way in needs a way out and a way to see it.
- **Connection modes.** Local and remote, multi-environment.
- **Languages.** Translate user-facing copy in `apps/web/src/i18n/translations`
  ([14_i18n.md](docs/internals/14_i18n.md)).
- **Docs.** Check whether the change makes existing guidance inaccurate.

## Toolchain and dev servers

- Node 26 and pnpm 12 (see `package.json` `engines` and `packageManager`). Install with `pnpm i`.
- Setup, ports and seeding: [00_development.md](docs/operations/00_development.md).
- Start dev servers and builds from your own shell so they exit with your session. Do not detach
  them unless asked.
- Put extra `git worktree`s next to this one, not in a temp folder, and remove them when done.

## Verifying

- Iterate with `vp test run <files>` (add `-t "<name>"` for large files) and `pnpm typecheck`.
- Follow [15_testing.md](docs/internals/15_testing.md) for what to test, draining async work (no
  sleeps or polling) and browser tests.
- Give user-visible frontend changes one pass in the real app and fix anything rough before
  handing back.

## Commits and pull requests

- Work on a branch, never directly on the main branch. Conventional, plain-language titles:
  `fix(web): new threads no longer spike CPU`.
- Body: the problem in a sentence or two, then how you fixed it. No agent attribution (see
  Principles).
- UI changes get before/after screenshots in the pull request, not committed to the repository.

## Documentation

- `docs/internals/` is for decisions and their reasons, constraints across components, and traps
  that are hard to see in the source. Do not narrate code or list fields.
- `docs/user/` helps users get things done in the product's voice.
- `docs/operations/` holds setup, release and debugging runbooks.
- When a documented decision changes, rewrite the affected text instead of appending.

## Where code lives

- `apps/server`: WebSocket server, event-sourced orchestration (`Orchestrator` → `EventSink` →
  `EffectWorker`), providers, checkpointing. Read
  [02_effect-services.md](docs/internals/02_effect-services.md).
- `apps/web`: React/Vite UI. `apps/desktop` wraps it in the Tauri desktop app
  ([18_desktop.md](docs/internals/18_desktop.md)); `packages/desktop-core` holds its Node services.
- `packages/contracts`: Effect/Schema wire contracts and small derived helpers.
- `packages/shared`: shared runtime utilities, subpath exports, no barrel.
- `packages/client-runtime`: client connection and domain state.

| Area                                | Read first                                                                                               |
| ----------------------------------- | -------------------------------------------------------------------------------------------------------- |
| Architecture & orchestration        | [00_glossary.md](docs/internals/00_glossary.md), [01_architecture.md](docs/internals/01_architecture.md) |
| Server Effect services & errors     | [02_effect-services.md](docs/internals/02_effect-services.md)                                            |
| Providers & ACP                     | [03_providers.md](docs/internals/03_providers.md)                                                        |
| Auth, MCP, assets, security         | [04_environment-auth.md](docs/internals/04_environment-auth.md)                                          |
| Remote routes, peer links, previews | [05_remote.md](docs/internals/05_remote.md)                                                              |
| Server updates & crash recovery     | [07_server-updates.md](docs/internals/07_server-updates.md)                                              |
| Client connection & sync runtime    | [09_connection-runtime.md](docs/internals/09_connection-runtime.md)                                      |
| Web UI primitives & styles          | [10_web-ui.md](docs/internals/10_web-ui.md)                                                              |
| Translations & UI copy              | [14_i18n.md](docs/internals/14_i18n.md)                                                                  |
| Tests                               | [15_testing.md](docs/internals/15_testing.md)                                                            |
| Wire budgets & performance          | [16_performance-regressions.md](docs/internals/16_performance-regressions.md)                            |
| Repo & package scripts              | [17_scripts.md](docs/internals/17_scripts.md)                                                            |
| Desktop app (Tauri)                 | [18_desktop.md](docs/internals/18_desktop.md)                                                            |

## Taste

- Complexity belongs at the adapter boundary. Orchestration stays pure, UI stays dumb.
- Client mutations use `createEnvironmentRpcCommand`, declare protected methods in
  `CLIENT_GUARDED_RPC_SCOPES`, and gate UI with `permissionAtom`; the server stays authoritative.
- Server features are Effect services using `Effect.fn("Service.operation")` with thin transport
  handlers.
- `apps/web/src/components/ui` exports own their look (`shadcn/no-restyle` enforces this).
- Inferred types over annotations. No `any`.
- Default to no comment. Write one only for a constraint, quirk or invariant the code cannot show.
- React effects are only for synchronizing with external systems. Derive in render, act in
  handlers; a remaining effect states its reason via
  `// oxlint-disable-next-line devbench/no-unreasoned-state-sync -- <why>`.
- If a rule here fights the task in front of you, say so and get the user's sign-off first.
