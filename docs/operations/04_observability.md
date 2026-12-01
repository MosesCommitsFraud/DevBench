# Observability

Server observability stays on the machine and has two outputs: pretty stdout logs (not persisted locally, except SSH-managed launches at `~/.devbench/ssh-launch/<state>/server.log`) and a local NDJSON trace file (always on). DevBench sends no traces, metrics or logs anywhere.

## Local traces and event-loop stalls

Default trace paths (`server.trace.ndjson`):

- Production / explicit `--home-dir` / `DEVBENCH_HOME`: `<home>/userdata/logs/server.trace.ndjson`
- Linked worktree dev run: `<worktree>/.devbench/userdata/logs/server.trace.ndjson`
- Non-worktree dev run: `~/.devbench/dev/logs/server.trace.ndjson`

Summarize counts, rates, and latency percentiles offline (even while a server is stalled or stopped):

```sh
devbench trace summary --since 30m --limit 40
# Set DEVBENCH_TRACE_FILE=/path/to/server.trace.ndjson for dev or copied traces
```

Logs emitted inside an active span (`Effect.log*`) attach to it as span events.

Event-loop stalls (>2 s) write `server.eventLoop.stall` spans and append to `event-loop-stalls.ndjson` beside the trace file. SQLite spans carry `db.connection` (`writer`/`reader`) and `db.lock_wait_ms` (queue wait off the event loop—subtract it before blaming query speed).

At trace level Info or above (the default), with timing enabled, the local server file samples routine spans: SQLite, workflow runs (step code, retry schedules, cleanup and the agent threads a run starts are excluded; spans an author adds in the workflow body itself are sampled), and spans marked with `routineSpan` from `@devbench/shared/observability` (high-volume lookups and sweeps). A routine span that succeeds in under 10 ms without events is kept only when its own span ID ends in `00` (about one in 256). The key is per span, not per trace or parent, because background fibers share the server's boot trace and recurring ticks reuse one parent span. Counts and averages for these spans in the local file and Settings → Diagnostics are therefore a biased sample. `DEVBENCH_TRACE_MIN_LEVEL=Debug` keeps everything.

## Configuration

- **Trace tuning:** `DEVBENCH_TRACE_FILE`, `DEVBENCH_TRACE_MAX_BYTES`, `DEVBENCH_TRACE_MAX_FILES`, `DEVBENCH_TRACE_MIN_LEVEL`, `DEVBENCH_TRACE_TIMING_ENABLED`.
- **Instrumentation rules:** Trace operation boundaries via `Effect.fn("Service.operation")` (see [Effect services](../internals/02_effect-services.md)).

## Heap snapshots

On macOS and Linux (not Windows), send `SIGUSR2` to the server PID from `server-runtime.json` (in the server's state dir beside `logs/`) to write `<logsDir>/server-<pid>-<timestamp>.heapsnapshot` for Chrome DevTools Memory tab:

```sh
pid="$(jq .pid "${DEVBENCH_HOME:-$HOME/.devbench}/userdata/server-runtime.json")"
ps -p "$pid" -o command=   # verify it is the DevBench server—never signal desktop or launcher
kill -USR2 "$pid"
```

- Writing pauses the server (up to a minute+ on large heaps) and needs roughly as much free RAM as the heap—send once, and avoid on a swapping host.
- Snapshots contain tokens, secrets, and thread content. Never share them publicly, and delete them manually when finished.
