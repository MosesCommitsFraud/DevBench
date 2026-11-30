<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import { Channel } from "@tauri-apps/api/core";
  import { Terminal } from "@xterm/xterm";
  import { FitAddon } from "@xterm/addon-fit";
  import "@xterm/xterm/css/xterm.css";
  import { ArrowLeft, Maximize, Minimize, ClipboardPaste, RefreshCw } from "@lucide/svelte";
  import { sessionsApi } from "../lib/api";
  import { t } from "../lib/i18n.svelte";
  import { theme } from "../lib/theme.svelte";
  import { terminalFont, terminalTheme } from "../lib/termPalette";
  import { isLive, sessions, statusDot } from "../lib/sessions.svelte";
  import ErrorNote from "./ErrorNote.svelte";

  // A devbenchd session's terminal. Closing it only detaches: the program keeps running in the
  // daemon, and opening it again shows the screen as it is.
  let { id, onClose }: { id: number; onClose: () => void } = $props();

  let root: HTMLDivElement;
  let host: HTMLDivElement;
  let term: Terminal | null = null;
  let fit: FitAddon | null = null;
  let observer: ResizeObserver | null = null;
  let attached = $state(false);
  let problem = $state("");
  let fullscreen = $state(false);

  const info = $derived(sessions.list.find((s) => s.id === id));
  const ended = $derived(!!info && !isLive(info.status));

  // Frames as devbenchd sends them: one byte kind, 8 bytes session id, then the data.
  const OUTPUT = 1;
  const SNAPSHOT = 3;
  function onFrame(buf: ArrayBuffer) {
    const bytes = new Uint8Array(buf);
    if (bytes.length < 9 || !term) return;
    const data = bytes.subarray(9);
    if (bytes[0] === SNAPSHOT) {
      term.reset();
      term.write(data);
    } else if (bytes[0] === OUTPUT) {
      term.write(data);
    }
  }

  async function attach() {
    problem = "";
    fit!.fit();
    const channel = new Channel<ArrayBuffer>();
    channel.onmessage = onFrame;
    try {
      await sessionsApi.attach(id, term!.cols, term!.rows, channel);
      attached = true;
      term?.focus();
    } catch (e) {
      attached = false;
      problem = (e as { message?: string }).message ?? String(e);
    }
  }

  async function paste() {
    const text = await navigator.clipboard.readText().catch(() => "");
    if (text) term?.paste(text);
    term?.focus();
  }

  async function toggleFullscreen() {
    if (document.fullscreenElement) await document.exitFullscreen();
    else await root.requestFullscreen();
  }

  onMount(() => {
    const encoder = new TextEncoder();
    term = new Terminal({
      fontFamily: terminalFont,
      fontSize: 13,
      lineHeight: 1.25,
      cursorBlink: true,
      scrollback: 10000,
      theme: terminalTheme(),
    });
    fit = new FitAddon();
    term.loadAddon(fit);
    term.open(host);
    const send = (bytes: Uint8Array) => {
      if (attached) void sessionsApi.input(id, Array.from(bytes)).catch(() => {});
    };
    term.onData((d) => send(encoder.encode(d)));
    term.onBinary((d) => send(Uint8Array.from(d, (c) => c.charCodeAt(0))));
    term.attachCustomKeyEventHandler((e) => {
      if (e.type === "keydown" && e.ctrlKey && e.shiftKey && e.code === "KeyC") {
        void navigator.clipboard.writeText(term!.getSelection());
        return false;
      }
      if (e.type === "keydown" && e.ctrlKey && e.shiftKey && e.code === "KeyV") {
        void paste();
        return false;
      }
      return true;
    });
    term.onResize(({ cols, rows }) => {
      if (attached) void sessionsApi.resize(id, cols, rows).catch(() => {});
    });
    observer = new ResizeObserver(() => fit?.fit());
    observer.observe(host);
    void attach();
  });

  $effect(() => {
    void theme();
    if (term) term.options.theme = terminalTheme();
  });

  onDestroy(() => {
    observer?.disconnect();
    if (attached) void sessionsApi.detach(id).catch(() => {});
    term?.dispose();
  });
</script>

<svelte:document onfullscreenchange={() => (fullscreen = !!document.fullscreenElement)} />

<div class="term" bind:this={root}>
  <header>
    <button class="btn ghost back" onclick={onClose}><ArrowLeft size={16} strokeWidth={1.5} />{t("vnc.close")}</button>
    <div class="title">
      {#if info}<span class="dot {statusDot(info.status)}"></span>{/if}
      <span>{info?.title ?? ""}</span>
      {#if info}<span class="secondary">{t(`sessions.status.${info.status.state}` as Parameters<typeof t>[0])}</span>{/if}
    </div>
    <div class="tools">
      <button class="btn ghost icon" title={t("term.paste")} aria-label={t("term.paste")} onclick={paste}>
        <ClipboardPaste size={16} strokeWidth={1.5} />
      </button>
      <button class="btn ghost icon" title={t("vnc.fullscreen")} aria-label={t("vnc.fullscreen")} onclick={toggleFullscreen}>
        {#if fullscreen}<Minimize size={16} strokeWidth={1.5} />{:else}<Maximize size={16} strokeWidth={1.5} />{/if}
      </button>
    </div>
  </header>
  <div class="stage">
    <div class="host" bind:this={host}></div>
    {#if problem || ended}
      <div class="state">
        <p class="secondary">{t("sessions.ended")}</p>
        {#if problem}<ErrorNote message={problem} center />{/if}
        {#if problem && !ended}
          <button class="btn primary" onclick={attach}><RefreshCw size={16} strokeWidth={1.5} />{t("sessions.retry")}</button>
        {/if}
      </div>
    {/if}
  </div>
</div>

<style>
  .term {
    position: fixed;
    inset: 40px 0 0 0;
    z-index: 40;
    display: grid;
    grid-template-rows: 48px minmax(0, 1fr);
    background: var(--sunken);
    animation: enter var(--enter) var(--ease);
  }
  header {
    display: grid;
    grid-template-columns: 1fr auto 1fr;
    align-items: center;
    gap: 16px;
    padding: 0 8px;
    border-bottom: 1px solid var(--line);
    background: var(--bg);
  }
  .back {
    justify-self: start;
  }
  .title {
    display: flex;
    align-items: center;
    gap: 10px;
    font-weight: 500;
    white-space: nowrap;
  }
  .tools {
    display: flex;
    justify-content: flex-end;
    gap: 4px;
  }
  .stage {
    position: relative;
    min-height: 0;
    padding: 12px 4px 4px 16px;
  }
  .host {
    width: 100%;
    height: 100%;
  }
  .host :global(.xterm-viewport) {
    background: transparent !important;
  }
  .state {
    position: absolute;
    inset: auto 0 0 0;
    display: grid;
    justify-items: center;
    gap: 8px;
    padding: 16px;
    text-align: center;
    background: color-mix(in srgb, var(--sunken) 88%, transparent);
    border-top: 1px solid var(--line);
  }
  .state p {
    margin: 0;
  }
</style>
