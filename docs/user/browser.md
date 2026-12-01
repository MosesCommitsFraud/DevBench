# Built-in browser

DevBench includes a built-in preview browser beside your conversation so you and your agents can inspect local dev servers, record flows, and test web apps without leaving the thread.

## Open and navigate

- Open the right panel in a thread and choose **Browser** (or click a running dev server in the thread's **Servers** list).
- **Where tabs run**: Tabs stream from the environment's headless Chromium (~120 MB one-time download; see [Browser host setup](./remote-access.md#browser-host-setup)), in the Windows desktop app as on the web. Copy, paste, file pickers and downloads go through the stream; **Open in system browser** in the address bar opens the page in your own browser.

## Profiles, viewports, and settings

Configure defaults in **Settings → Browser**:

- **Browser profiles**: Maintain separate cookie/storage profiles and set a **Default browser profile**.
- **Viewport, zoom & appearance**: Set **Default browser viewport** (fill, freeform, or phone/tablet presets with portrait/landscape rotation), **Default browser zoom**, and **Default browser appearance** (system/light/dark).
- **Links & search**: Configure **Open links in** and **Search engine**.

## Recordings

- **Screen recordings**: Agents can record a tab while they work. **Settings → Browser → Browser recording frame rate** sets the frame rate.

## Agent browser access

Agents can open tabs, navigate, click, type, inspect accessibility snapshots, and take screenshots using DevBench's `preview_*` tools.

- Toggle **Settings → Browser → Agent browser access** (per environment or project override; takes effect when the next agent session starts).
- **Floating preview**: By default, agent-opened tabs float over chat, and closing the right panel floats its browser tab (**Settings → Browser → Auto-show floating preview**). Turn this off to open agent tabs in the right panel instead and to close the panel without a float.
- **Take control**: Click **Take control** before interacting with an agent's tab, and release control when you want the agent to resume.
