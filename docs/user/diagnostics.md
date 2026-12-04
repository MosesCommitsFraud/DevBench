# Background activity, power, and diagnostics

Control how aggressively DevBench runs background checks, keep your computer awake while agents work, inspect server health, and analyze local trace files.

## Background activity and power

Configure under **Settings → Threads → Background activity** (per environment):

- **Background activity**: Choose **Balanced**, **Performance**, or **Battery saver**—or expand **Advanced** to customize pausing on host lock / low-power / battery, **Git fetch interval**, and provider health check intervals.
- **Keep awake while agents work**: Prevents the host OS from sleeping while an agent turn is running.
- **Continue threads after restarts**: Automatically resumes supported active threads after an update, crash, or reboot ([details](./updating.md#continue-threads-after-restarts)).

Elsewhere:

- **Settings → Providers → Advanced → Provider update checks**: Enables checking for newer provider CLIs and updated model catalogs.
- **Settings → Worktrees → Artifacts and logs / Delete now**: Manage disk cleanup ([Storage cleanup](./project-settings.md#storage-cleanup)) and database compaction ([Reclaim database space](./background-service.md#reclaim-database-space)).

## Diagnostics view

Open **Settings → About → Diagnostics** (select an environment) to inspect:

- Live server logs and recent failures
- Trace spans and CPU/memory resource history
- Running child processes (with controls to signal or stop them)

Everything shown there is read from files and processes on that machine. DevBench sends no diagnostics, traces, or metrics anywhere.

## Inspect local trace files (`devbench trace`)

Summarize latency, rates, interrupts, and failures from the server's rotated trace files directly from the host terminal:

```sh
devbench trace summary                    # Top 25 busiest spans
devbench trace summary --since 30m        # Spans ended in the last 30 minutes
devbench trace summary --since 2h --limit 50
```

Pass `--base-dir <path>` (or set `DEVBENCH_HOME`) for a non-default data directory.
