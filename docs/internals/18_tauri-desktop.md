# Tauri desktop shell

`apps/desktop-tauri` is the desktop app that replaces the Electron shell in `apps/desktop`. Both
stay in the repository until the Tauri shell covers what the Electron one does; then
`apps/desktop` goes. Only the Tauri shell is released. This page records how the Tauri shell is put together and what it does not
do yet.

## Shape

- **Rust shell** (`src-tauri`): one window, the server's lifecycle, and the commands behind
  `window.desktopBridge`. Single instance, `devbench://` links, window state, native dialogs,
  notifications and the updater come from Tauri plugins.
- **Server**: started by the shell as a child process with `--mode desktop` and a bootstrap
  envelope on stdin (`--bootstrap-fd 0`), the same envelope the Electron shell sends over fd 3.
  Development runs `node apps/server/src/bin.ts`; packaged builds run the single-executable CLI
  runtime from the CLI archive (`resources/server/devbench.exe` with its `client/`,
  `resource-monitor/` and native `node_modules`), so the app needs no separate Node install.
- **Desktop host**: a second child, the same executable run as `devbench __desktop-host` (or
  `node apps/server/src/bin.ts __desktop-host` in development). It runs the desktop services
  both shells share, from `packages/desktop-core`: SSH environments and their password prompts,
  network access and Tailscale Serve, WSL detection, the `devbench` command, provider sign-in
  and editor probes.
- **Bridge** (`src/bridge.ts`): a classic script, bundled with `vp pack` and injected into the
  window as an initialization script. It installs `window.desktopBridge` only in the top-level
  page of the app's own origin.

## Decisions

- **The app is served by its own server, same origin.** Packaged builds load
  `http://127.0.0.1:<port>/`, the web build the server already serves. The renderer then needs no
  CORS, no custom scheme, and no Local Network Access exemption, and behaves like the browser
  build that is tested most. Development loads the Vite server instead and talks to the server
  directly (the bridge's bootstrap URLs; the dev server is not given `VITE_DEV_SERVER_URL`, so
  the app does not go through the Vite proxy, which targets the default port).
- **The port is sticky.** The origin carries the app's `localStorage`, so a new port would look
  like a new browser profile. The shell remembers the port in `<state dir>/desktop-port` and
  reuses it while it is free, else takes the next free one from 3773 up.
- **The window waits for the server.** The app's first requests fail against a server that is
  still migrating, so the window shows a local page until the readiness check passes
  (`/.well-known/devbench/desktop-readiness`, answered with an HMAC of a per-launch secret, which
  also proves the port belongs to this launch). Then it navigates to the app.
- **Synchronous bridge methods read injected data.** Tauri IPC is asynchronous, but the contract
  has synchronous methods (`getLocalEnvironmentBootstraps`, `getAppBranding`, the locale). The
  shell chooses the port before it creates the window and injects that data with the bridge as
  `window.__DEVBENCH_DESKTOP__`.
- **Commands are granted to one origin.** `build.rs` lists every command, which makes Tauri
  require a permission per command. Tauri checks a call against the Origin of the frame that
  makes it, and on Windows its IPC script also runs in subframes, so a grant for every loopback
  port would hand the session token to any local page the app frames (a project's dev server, an
  MCP app). The shell therefore has no static capability: at startup, once the port is chosen, it
  grants the commands (`BRIDGE_PERMISSIONS` in `lib.rs`) to the window for exactly the origin it
  loads, the server's in packaged builds and the Vite server's in development. The server keeps
  that port across restarts; if it cannot, it fails instead of moving to an origin without the
  grant. Navigation to any other origin is cancelled and web links open in the system browser.
- **The server dies with the app.** On Windows the server runs in a job object that kills its
  whole process tree when the app exits, even if the app crashes. The shell restarts a crashed
  server on the same port, at most three times in two minutes; the local bearer session survives
  restarts because sessions are stored by the server.
- **Own title bar on Windows.** The window is frameless. The bridge draws the caption buttons,
  starts window drags on elements whose computed `-webkit-app-region` is `drag` (the same CSS the
  Electron shell honors), and stands in for `navigator.windowControlsOverlay` with a 40 px title
  bar so the web app's `.wco` layout leaves room for the buttons.
- **Shared state stays compatible.** Client settings are the same `client-settings.json` in the
  DevBench state directory that the Electron shell uses. The connection catalog holds credentials
  for remote environments, so the shell keeps it in its own file, encrypted with DPAPI for the
  Windows user; the Electron catalog (Chromium `safeStorage`) is not read.
- **Updates come from the GitHub releases of this repository** through `tauri-plugin-updater`
  and `latest.json`, with the identifier and public key of the earlier Tauri builds, so installs
  of those versions update into this app. See the [release runbook](../operations/03_release.md).
- **Shared desktop services run in Node, not Rust.** SSH environments, network access, WSL,
  the CLI command and provider sign-in were written for the Electron main process as Effect
  services without Electron in them. They live in `packages/desktop-core`, which both shells use;
  the Electron app supplies its window where a service needs one (SSH password prompts), and the
  desktop host supplies the Tauri shell instead. Rewriting them in Rust would fork their behavior.
- **The host talks over stdio, not a port.** The shell writes newline-delimited JSON to the
  host's stdin and reads its stdout (`DesktopHostProtocol.ts`), so no listener exists for another
  process to find and the parent is the only caller. The page reaches the host through one
  command, `host_call`, granted like every other command to the app's origin, and the shell
  passes on only the methods in `PAGE_METHODS` (`host.rs`); `shell.*` methods and the claimed
  catalog save stay with the shell. Password prompts and their settlement come back as events.
- **The host is the server executable.** Packaged builds already ship the single-executable CLI,
  so the host is a hidden CLI command, not a second runtime. Its bundle must stay free of ESM
  imports of external packages, which is why the managed policy takes its `ffi-rs` loader from
  the caller (`require` here, `import()` in Electron's CommonJS bundle).
- **Network access restarts the server, not the app.** The host resolves how the server
  listens (the managed policy can narrow it, and network access needs an address to advertise),
  and the shell restarts only the server on the same port with the new bootstrap; the page keeps
  its origin and reconnects. A loopback server starts before the host answers; one that should
  listen wider waits for it. Turning the local environment off or on relaunches the app, because
  the page reads the local environment synchronously when it loads. With it off no server runs,
  and packaged builds serve the bundled web app on the same port themselves (`static_site.rs`).
- **SSH tunnel claims follow the page.** A tunnel opened while adding an SSH environment stays
  only if the connection catalog is saved with its claim; the host writes that catalog through
  the shell and drops unsaved claims when the page reloads, as Electron does per renderer.
- **The WSL backend does not run yet.** The host reports the distros and saves the settings, but
  turning the backend on fails with a message, and a backend another shell enabled shows that
  message in Settings. Running it needs the backend pool and its runtime archive in the host.

## Bridge coverage

Methods the web app checks before offering a feature return "not available" answers it already
handles in browsers: empty lists, a disabled state, or a rejected promise for actions.

| Area                                  | Methods                                                                                                                                                                                                                                            | State                                        |
| ------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------- |
| Local environment                     | `getLocalEnvironmentBootstraps`, `getLocalEnvironmentBearerToken`, `getLocalEnvironmentEnabled`, `getDatabaseMigrationProgress`                                                                                                                    | Implemented                                  |
| Persistence                           | `getClientSettings`, `setClientSettings`, `getConnectionCatalog`, `setConnectionCatalog` (with an SSH tunnel claim through the host)                                                                                                               | Implemented                                  |
| Platform and branding                 | `getClientPlatform`, `getAppBranding`, `getSystemLocale`, `getPreferredSystemLanguages`                                                                                                                                                            | Implemented                                  |
| Dialogs and links                     | `pickFolder`, `pickProjectFavicon`, `pickThemeFiles`, `openExternal` (http, https, mailto only), `toLocalBackendPath` (primary only)                                                                                                               | Implemented                                  |
| Window                                | `setTheme`, `revealWindow`, `getWindowFullscreenState`, `onWindowFullscreenStateChange`, `getWindowZoomFactor` (always 1)                                                                                                                          | Implemented                                  |
| Notifications                         | `setNotificationBadge` (taskbar overlay), `onNotificationBadgeClear`; web `Notification` goes to the OS without click handling                                                                                                                     | Implemented                                  |
| Updates                               | `getUpdateState`, `checkForUpdate`, `downloadUpdate`, `installUpdate`, `onUpdateState`, `setUpdateChannel` (`latest` only)                                                                                                                         | Implemented; off in development builds       |
| App links                             | `webLinks.setReady`, `webLinks.onOpen` (`devbench://` and web links from the OS)                                                                                                                                                                   | Implemented                                  |
| Context menus, paste                  | `showContextMenu` (resolves `null`; the web app draws its own menus), `pasteAsText`                                                                                                                                                                | Implemented                                  |
| SSH environments                      | `discoverSshHosts`, `resolveSshHost`, `ensureSshEnvironment`, `fetchSshEnvironmentDescriptor`, `bootstrapSshBearerSession`, `fetchSshSessionState`, `releaseSshTunnelClaim`, `disconnectSshEnvironment`, `resolveSshPasswordPrompt`, prompt events | Implemented (host)                           |
| WSL                                   | `getWslState`, `setWslDistro`, `setWslOnly`; `setWslBackendEnabled(true)` rejects                                                                                                                                                                  | State and settings (host); backend pending   |
| Network access                        | `getServerExposureState`, `getAdvertisedEndpoints`, `setServerExposureMode`, `setTailscaleServeEnabled`                                                                                                                                            | Implemented (host)                           |
| Embedded browser                      | `preview` is absent; tabs stream from the server's browser as on the web                                                                                                                                                                           | Pending                                      |
| Turning off the local environment     | `setLocalEnvironmentEnabled` (relaunches)                                                                                                                                                                                                          | Implemented (host)                           |
| Provider sign-in through the app      | `receiveProviderAuthCallback`, `cancelProviderAuthCallback` (loopback callback as in Electron)                                                                                                                                                     | Implemented (host)                           |
| CLI command, drag-out, media, editors | `cliCommand.*` and `probeRemoteEditors` (host), `readMedia` (shell, without the page's cookies); `startFileDrag` (false), `getPathForFile` (empty string)                                                                                          | Implemented; drag-out and file paths pending |
| macOS only                            | `openSystemSettings`, `checkSystemPermission` (false), `appleSpeech` (absent)                                                                                                                                                                      | Not planned on Windows                       |
| No equivalent needed                  | `onTrackpadScrollBegin/End`, `onMenuAction`, `onQuitShortcut`, `appActivation.*` (no-ops)                                                                                                                                                          | Pending where the Electron shell has a use   |

## Traps

- The host's stdout is the protocol. It routes Effect's loggers and `console.log` to stderr at
  startup; anything else that prints to stdout breaks the connection.
- Turning the local environment on or off restarts the app. Under `vp run dev:tauri` the
  restarted app outlives `tauri dev`, which stops the Vite server, so restart the dev launcher.

- Initialization scripts run before the document has an `<html>` element; anything that touches
  the DOM waits for it.
- `reqwest` is built without a TLS provider (the updater picks one), so the shell installs the
  `ring` provider before it creates any HTTP client.
- `tauri dev` watches `src-tauri` only. After changing `src/`, rebuild the bridge (`vp pack`) and
  touch `src-tauri/build.rs`, or restart `vp run dev:tauri`, which does both.
- After changing the grant, check it by hand: start the app with WebView2 remote debugging (see
  the [development runbook](../operations/00_development.md#tauri-desktop-shell)), serve any page
  on another loopback port, add it to the app as an iframe, and call
  `window.__TAURI_INTERNALS__.invoke("local_bearer_token")` from both frames over the DevTools
  protocol. The app's page must get the token and the framed page "not allowed".
