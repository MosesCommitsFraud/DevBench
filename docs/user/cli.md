# CLI reference (`devbench`)

The `devbench` command runs and manages DevBench servers, background services, remote access, threads, workflows, and diagnostics. Run `devbench --help` or `devbench <command> --help` for full flags.

See [Install DevBench](./install.md#command-line) for installation.

## Running and connecting

| Command                  | Description                                                                                                                      |
| ------------------------ | -------------------------------------------------------------------------------------------------------------------------------- |
| `devbench [path]` / `devbench start` | Start a foreground server and open the web app (optionally in a project directory).                                              |
| `devbench serve`               | Start the server without opening a browser (`--lan`, `--tailscale-serve`, `--host`, `--port`, `--base-dir`).                     |
| `devbench app [path]`          | Open a directory as a project/thread in the running desktop app.                                                                 |
| `devbench up`                  | Interactive setup for LAN access plus background service (`--lan`, `--no-lan`, `--yes`).                                        |
| `devbench status`              | Show how other devices can reach this host (`--json`).                                                                           |
| `devbench pair`                | Generate a one-time pairing URL / QR code (`--tailscale`, `--scope <scope>`).                                                    |

## Background service and updates

| Command                       | Description                                                                                                                                         |
| ----------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------- |
| `devbench service`                  | Manage the background service (`install`, `status`, `restart`, `uninstall`, `protect [--undo]`). See [Background service](./background-service.md). |
| `devbench update [version]`         | Update `devbench` and the service (`--channel nightly`, `--allow-downgrade`, `--yes`).                                                                    |
| `devbench install` / `devbench uninstall` | Install or remove the `devbench` launcher and background service (keeps `~/.devbench/userdata`).                                                                |

## Threads, projects, and workflows

| Command       | Description                                                                                                                                                                                                   |
| ------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `devbench thread`   | Script threads on the host (`start`, `send`, `show`, `list`; supports `--wait`, `--json`, `--worktree`, `--provider`, `--model`, `--option`). See [Host scripts](./outside-agents.md#host-scripts-devbench-thread). |
| `devbench project`  | Manage projects on the host (e.g. `devbench project add <path> --track <folder>`).                                                                                                                                  |
| `devbench workflow` | Start and steer durable workflows (`start`, `list`, `show`, `resume`, `cancel`, `questions`, `signal`, `withdraw`, `hooks`, `store`). See [Workflows](./workflows.md).                                        |

## Environments, auth, themes, and policy

| Command          | Description                                                                                                                                            |
| ---------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `devbench environment` | Link or manage peer environments (`devbench environment link <addr> --pairing-code <code> --access <mode>`, `--from <file>`).                                |
| `devbench auth`        | Manage pairing codes and sessions (`pairing create`, `session list/revoke/issue`).                                                                     |
| `devbench theme`       | Manage server-published themes (`set <id>`, `clear`, `show`). See [Appearance](./appearance.md#environment-themes).                                    |
| `devbench policy`      | Validate, inspect, and generate MDM/GPO templates for [managed policies](./managed-policy.md) (`check`, `show`, `settings`, `templates`).              |

## Diagnostics and maintenance

| Command            | Description                                                                                                |
| ------------------ | ---------------------------------------------------------------------------------------------------------- |
| `devbench doctor`        | Inspect database size and reclaim disk space (`--dry-run`, `--fix`).                                       |
| `devbench browser setup` | One-time Linux host setup (AppArmor sandbox profile, libraries, fonts) for the headless preview browser.   |
| `devbench trace summary` | Summarize local server trace latency and errors (`--since 30m`, `--limit 50`).                             |
