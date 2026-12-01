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

## Bridge coverage

Methods the web app checks before offering a feature return "not available" answers it already
handles in browsers: empty lists, a disabled state, or a rejected promise for actions.

| Area                                  | Methods                                                                                                                                                                                                                                                                      | State                                      |
| ------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------ |
| Local environment                     | `getLocalEnvironmentBootstraps`, `getLocalEnvironmentBearerToken`, `getLocalEnvironmentEnabled`, `getDatabaseMigrationProgress`                                                                                                                                              | Implemented                                |
| Persistence                           | `getClientSettings`, `setClientSettings`, `getConnectionCatalog`, `setConnectionCatalog`                                                                                                                                                                                     | Implemented                                |
| Platform and branding                 | `getClientPlatform`, `getAppBranding`, `getSystemLocale`, `getPreferredSystemLanguages`                                                                                                                                                                                      | Implemented                                |
| Dialogs and links                     | `pickFolder`, `pickProjectFavicon`, `pickThemeFiles`, `openExternal` (http, https, mailto only), `toLocalBackendPath` (primary only)                                                                                                                                         | Implemented                                |
| Window                                | `setTheme`, `revealWindow`, `getWindowFullscreenState`, `onWindowFullscreenStateChange`, `getWindowZoomFactor` (always 1)                                                                                                                                                    | Implemented                                |
| Notifications                         | `setNotificationBadge` (taskbar overlay), `onNotificationBadgeClear`; web `Notification` goes to the OS without click handling                                                                                                                                               | Implemented                                |
| Updates                               | `getUpdateState`, `checkForUpdate`, `downloadUpdate`, `installUpdate`, `onUpdateState`, `setUpdateChannel` (`latest` only)                                                                                                                                                   | Implemented; off in development builds     |
| App links                             | `webLinks.setReady`, `webLinks.onOpen` (`devbench://` and web links from the OS)                                                                                                                                                                                             | Implemented                                |
| Context menus, paste                  | `showContextMenu` (resolves `null`; the web app draws its own menus), `pasteAsText`                                                                                                                                                                                          | Implemented                                |
| SSH environments                      | `discoverSshHosts` (empty), `resolveSshHost`, `ensureSshEnvironment`, `fetchSshEnvironmentDescriptor`, `bootstrapSshBearerSession`, `fetchSshSessionState` (reject), `releaseSshTunnelClaim`, `disconnectSshEnvironment`, `resolveSshPasswordPrompt`, prompt events (no-ops) | Pending                                    |
| WSL                                   | `getWslState` (unavailable), `setWslBackendEnabled`, `setWslDistro`, `setWslOnly` (reject)                                                                                                                                                                                   | Pending                                    |
| Network access                        | `getServerExposureState` (local only), `getAdvertisedEndpoints` (empty), `setServerExposureMode`, `setTailscaleServeEnabled` (reject)                                                                                                                                        | Pending                                    |
| Embedded browser                      | `preview` is absent; tabs stream from the server's browser as on the web                                                                                                                                                                                                     | Pending                                    |
| Turning off the local environment     | `setLocalEnvironmentEnabled` (rejects)                                                                                                                                                                                                                                       | Pending                                    |
| Provider sign-in through the app      | `receiveProviderAuthCallback` (rejects), `cancelProviderAuthCallback`                                                                                                                                                                                                        | Pending                                    |
| CLI command, drag-out, media, editors | `cliCommand.*` (unsupported state), `startFileDrag` (false), `readMedia` (null), `probeRemoteEditors` (empty), `getPathForFile` (empty string)                                                                                                                               | Pending                                    |
| macOS only                            | `openSystemSettings`, `checkSystemPermission` (false), `appleSpeech` (absent)                                                                                                                                                                                                | Not planned on Windows                     |
| No equivalent needed                  | `onTrackpadScrollBegin/End`, `onMenuAction`, `onQuitShortcut`, `appActivation.*` (no-ops)                                                                                                                                                                                    | Pending where the Electron shell has a use |

## Traps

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
