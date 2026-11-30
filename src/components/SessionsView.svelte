<script lang="ts">
  import { open as pickFolder } from "@tauri-apps/plugin-dialog";
  import { FolderOpen, Plus, RefreshCw, Play, Square, Trash2, SquareTerminal } from "@lucide/svelte";
  import { sessionsApi, type Runner, type SessionInfo } from "../lib/api";
  import { t } from "../lib/i18n.svelte";
  import { notify, run } from "../lib/ui.svelte";
  import { connectSessions, isLive, sessions, statusDot } from "../lib/sessions.svelte";
  import ErrorNote from "./ErrorNote.svelte";

  let { onOpen }: { onOpen: (id: number) => void } = $props();

  let creating = $state(false);
  let folder = $state("");
  let kind = $state<"claude" | "shell">("claude");
  let prompt = $state("");
  let runner = $state<Runner>("claude_sandbox");
  let confirmed = $state(false);
  let starting = $state(false);

  async function choose() {
    const dir = await pickFolder({ directory: true, multiple: false, defaultPath: folder || undefined });
    if (typeof dir === "string") folder = dir;
  }

  async function start() {
    if (!folder) return notify(t("sessions.choose"), "error");
    starting = true;
    try {
      const info = await run(() =>
        sessionsApi.create({
          cwd: folder,
          kind: kind === "claude" ? { kind: "claude", prompt: prompt.trim() || null } : { kind: "shell" },
          runner: kind === "shell" ? "direct" : runner,
          title: null,
          cols: 120,
          rows: 32,
          confirmed_direct: kind === "claude" && runner === "direct" && confirmed,
        }),
      );
      creating = false;
      prompt = "";
      confirmed = false;
      onOpen(info.id);
    } catch {
      /* run() showed the error */
    } finally {
      starting = false;
    }
  }

  const act = (call: () => Promise<unknown>) => void run(call).catch(() => {});

  function folderName(path: string) {
    return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
  }

  const ordered = $derived([...sessions.list].sort((a, b) => Number(isLive(b.status)) - Number(isLive(a.status)) || b.id - a.id));
  const canStart = $derived(!!folder && !starting && !(kind === "claude" && runner === "direct" && !confirmed));

  function label(s: SessionInfo) {
    return t(`sessions.status.${s.status.state}` as Parameters<typeof t>[0]);
  }
</script>

<div class="sessions">
  <div class="page-head">
    <div>
      <span class="eyebrow">{t("sessions.experimental")}</span>
      <h1>{t("sessions.title")}</h1>
      <p>{t("sessions.intro")}</p>
    </div>
    {#if sessions.server && !creating}
      <button class="btn primary" onclick={() => (creating = true)}><Plus size={16} strokeWidth={1.5} />{t("sessions.new")}</button>
    {/if}
  </div>

  {#if sessions.problem}
    <div class="problem">
      <ErrorNote message={`${t("sessions.unreachable")}: ${sessions.problem}`} />
      <button class="btn ghost" onclick={() => void connectSessions()}><RefreshCw size={16} strokeWidth={1.5} />{t("sessions.retry")}</button>
    </div>
  {/if}

  {#if creating}
    <form
      class="card new"
      onsubmit={(e) => {
        e.preventDefault();
        void start();
      }}
    >
      <div class="field wide">
        <span>{t("sessions.folder")}</span>
        <div class="pick">
          <input class="mono" bind:value={folder} spellcheck="false" placeholder={t("sessions.folder")} />
          <button type="button" class="btn ghost" onclick={choose}><FolderOpen size={16} strokeWidth={1.5} />{t("sessions.pick")}</button>
        </div>
      </div>
      <div class="field">
        <span>{t("sessions.kind")}</span>
        <span class="seg">
          <button type="button" aria-pressed={kind === "claude"} onclick={() => (kind = "claude")}>{t("sessions.kind.claude")}</button>
          <button type="button" aria-pressed={kind === "shell"} onclick={() => (kind = "shell")}>{t("sessions.kind.shell")}</button>
        </span>
      </div>
      {#if kind === "claude"}
        <div class="field">
          <span>{t("sessions.runner")}</span>
          <span class="seg">
            <button type="button" aria-pressed={runner === "claude_sandbox"} onclick={() => (runner = "claude_sandbox")}>{t("sessions.runner.sandbox")}</button>
            <button type="button" aria-pressed={runner === "direct"} onclick={() => (runner = "direct")}>{t("sessions.runner.direct")}</button>
          </span>
          {#if runner === "claude_sandbox"}
            <small>{t("sessions.sandbox.note")}</small>
          {:else}
            <label class="confirm"><input type="checkbox" bind:checked={confirmed} />{t("sessions.direct.confirm")}</label>
          {/if}
        </div>
        <div class="field wide">
          <span>{t("sessions.prompt")}</span>
          <input bind:value={prompt} placeholder={t("sessions.prompt.hint")} />
        </div>
      {/if}
      <div class="actions wide">
        <button type="button" class="btn ghost" onclick={() => (creating = false)}>{t("sessions.cancel")}</button>
        <button type="submit" class="btn primary" disabled={!canStart}><Play size={16} strokeWidth={1.5} />{t("sessions.start")}</button>
      </div>
    </form>
  {/if}

  {#if sessions.server && ordered.length === 0 && !creating}
    <p class="muted">{t("sessions.empty")}</p>
  {:else if ordered.length}
    <div class="rows">
      {#each ordered as s (s.id)}
        {@const live = isLive(s.status)}
        <div class="row" class:ended={!live}>
          <span class="dot {statusDot(s.status)}"></span>
          <button class="name" disabled={!live} onclick={() => onOpen(s.id)}>
            {#if s.kind.kind === "shell"}<SquareTerminal size={14} strokeWidth={1.5} />{/if}
            <span>{s.title}</span>
          </button>
          <span class="secondary state">{label(s)}</span>
          <span class="mono muted where" title={s.cwd}>{folderName(s.cwd)}</span>
          <span class="mono muted tag">{s.kind.kind === "claude" && s.runner === "direct" ? t("sessions.noSandbox") : ""}</span>
          <span class="tools">
            {#if live}
              <button class="btn ghost" onclick={() => onOpen(s.id)}>{t("sessions.open")}</button>
              <button class="btn ghost icon" title={t("sessions.end")} aria-label={t("sessions.end")} onclick={() => act(() => sessionsApi.kill(s.id))}>
                <Square size={14} strokeWidth={1.5} />
              </button>
            {:else}
              {#if s.status.state === "resumable"}
                <button class="btn ghost" onclick={() => act(async () => onOpen((await sessionsApi.resume(s.id)).id))}>{t("sessions.resume")}</button>
              {/if}
              <button class="btn ghost icon" title={t("sessions.remove")} aria-label={t("sessions.remove")} onclick={() => act(() => sessionsApi.remove(s.id))}>
                <Trash2 size={14} strokeWidth={1.5} />
              </button>
            {/if}
          </span>
        </div>
      {/each}
    </div>
  {/if}
</div>

<style>
  .sessions {
    display: grid;
    gap: 20px;
    animation: enter var(--enter) var(--ease);
  }
  .page-head .eyebrow {
    display: block;
    margin-bottom: 2px;
  }
  .problem {
    display: flex;
    align-items: center;
    gap: 12px;
  }
  .new {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 16px;
    padding: 20px;
  }
  .wide {
    grid-column: 1 / -1;
  }
  .pick {
    display: flex;
    gap: 8px;
  }
  .pick input {
    flex: 1;
    min-width: 0;
  }
  .confirm {
    display: flex;
    align-items: flex-start;
    gap: 8px;
    font-size: 12px;
    line-height: 16px;
    color: var(--text-2);
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
  }
  .row {
    display: grid;
    grid-template-columns: 8px minmax(120px, 1.2fr) minmax(110px, auto) minmax(80px, 1fr) auto auto;
    align-items: center;
    gap: 12px;
    min-height: 48px;
    padding: 0 12px 0 20px;
  }
  .row.ended .name {
    color: var(--text-2);
  }
  .name {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    padding: 0;
    border: none;
    background: none;
    color: var(--text);
    font: inherit;
    font-weight: 500;
    text-align: left;
    cursor: pointer;
  }
  .name:disabled {
    cursor: default;
  }
  .name span,
  .where {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .name :global(svg) {
    color: var(--text-3);
    flex: none;
  }
  .tag {
    font-size: 11px;
  }
  .tools {
    display: flex;
    justify-content: flex-end;
    gap: 2px;
  }
  :global(.dot.wait) {
    background: var(--accent-text);
  }
</style>
