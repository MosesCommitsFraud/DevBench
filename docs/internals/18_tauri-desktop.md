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
  network access and Tailscale Serve, the WSL backend, the `devbench` command, provider sign-in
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
  server on the same port after a delay that doubles up to ten seconds, for as long as the app
  runs, as the Electron shell does; the local bearer session survives restarts because sessions
  are stored by the server.
- **A server that cannot start gets the recovery screen.** After three starts in a row that
  never became ready (or at once for the managed policy's exit code 77), the window shows the
  Electron shell's startup recovery screen with the server's last output, while restarts go on
  behind it. It is the splash page with `src/splash.ts` injected as a second initialization
  script, only into pages outside the app's origins, and translated from the app's own catalog
  (`src/i18n`, checked by `pnpm i18n:check` like the web and Electron catalogs) because it must
  work when the server, and the desktop host that is the same executable, cannot run. The shell
  renders states with `window.__devbenchSplash.render` and draws again when the page finishes
  loading, since an `eval` before that is lost. Buttons are links to
  `https://startup-recovery.invalid/<action>`, which the navigation handler cancels and runs, so
  the page needs no IPC grant.
- **Another server holding the DevBench home is found before the start.** The server's ownership
  lock is an exclusive SQLite transaction on `server-owner.sqlite`; the shell takes and drops the
  shared lock a SQLite reader would take (`LockFileEx` on SQLite's shared byte range), which fails
  only while that transaction is held, so it needs no SQLite of its own. It waits eight seconds
  for a server that is quitting (an update's relaunch), then shows the Electron dialog's text for
  the owner in `server-runtime.json`, with retry, stopping that server (not the background
  service, which its launcher would restart), and opening without the local environment for this
  launch. Exit code 78 from the server leads to the same screen.
- **A server a previous run left behind is stopped by its identity.** The shell writes
  `desktop-backend.json` with its own and its servers' PIDs and creation times (the child it
  spawned, and the server that recorded itself as the owner, in case a launcher sits between).
  At the next start, before the port is chosen, it stops those processes only if the run that
  recorded them is gone and each PID still has the recorded creation time. The job object makes
  this rare; it covers a server that ended up outside the job.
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
- **The update track picks the feed.** Stable reads the configured `latest.json`; Nightly reads
  `nightly.json` beside it (on GitHub, the fixed `nightly-feed` release). The comparator offers
  only builds of the chosen track, and only newer ones unless a track switch named its floor, as
  the Electron shell's `offerable` does. The track is saved by the desktop host
  (`shell.setUpdateChannel`), which owns `desktop-settings.json`.
- **The server reaches the app through two named pipes.** The server's desktop host channel
  (`DesktopHostReceiver`) reads the app's messages from one descriptor and writes its own to
  another; the Electron shell passes them as extra descriptors, which Rust's process API cannot
  on Windows. The shell creates `\\.\pipe\devbench-host-<random>` and its control twin per
  launch (one instance each, created first, remote clients refused), names them in the bootstrap
  (`desktopHostPipe`, `desktopHostControlPipe`), and serves them only once the client's PID is the
  server it spawned. The server opens them with `fs.openSync`, so the rest of the receiver works
  on descriptors as before. Over it the shell reports power as the Electron shell does on Windows
  (battery or AC, battery saver, idle time, a locked input desktop, sleep and resume from a
  suspend notification, and the CPU speed limit; no thermal state, which Windows does not give),
  and handles the server's update requests: check and download, report ready, install on commit.
  With the updater on it sends `desktopAppUpdate: true`, so the server leaves updating to the app.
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
- **The host runs the WSL backend; the shell keeps the Windows primary.** The Windows server's lifecycle
  is tied to the window's origin, its grant and the readiness page, so it stays in Rust. The WSL
  backend is the Electron one, moved to `packages/desktop-core` (backend manager, registry, WSL
  launch, runtime install into the distro, restart policy) and run by the host, which already has
  the WSL settings and starts it once the shell hands it the primary's port. The backend binds to
  the address the page uses: loopback with mirrored networking, where anything wider would reach
  the network, else the distro's NAT address, which only this machine can route to. Its bootstrap
  and readiness secrets go over `wsl.exe`'s stdin, never the command line. It dies with the host,
  which dies with the app (job object); inside the distro the server exits when its launcher goes.
- **The page's local environments change while it runs.** The web app polls
  `getLocalEnvironmentBootstraps`, so the bridge answers from a copy: the host sends the WSL entry
  (`localEnvironments.changed`, forwarded as `devbench://local-environments`) whenever the backend
  starts, stops or becomes ready, and a read of a copy older than a minute fetches a fresh one,
  since the bootstrap token rotates. Turning the WSL backend on or off needs no relaunch.
- **WSL-only mode keeps the page's origin.** With WSL only on, the desktop host runs the
  primary in WSL (`DesktopWslPrimary`, the WSL launch registered as `primary`) on the next free
  port after the page's, because mirrored networking shares loopback ports. The page stays on
  the shell's origin, served by the shell itself in packaged builds (`static_site.rs`, as without
  a local environment) and by Vite in development, so the grant, `localStorage` and the sticky
  port do not change. The shell shows the splash until the host reports the primary ready, then
  opens the page with the primary's bootstrap in a query parameter: the page reads its primary
  synchronously before the host could answer, so the bridge takes it from the URL, keeps it in
  `sessionStorage` for reloads and removes it from the URL before the app reads it. The bearer
  session comes from the host (`shell.primaryBearerToken`), which holds the WSL launch's bootstrap
  secret. A primary that comes back at another address reloads the page. Turning WSL only, the
  WSL backend or the distro on or off while WSL only is on relaunches the app. A distro that
  cannot run the server turns WSL only off (as the Electron shell does) and the splash says so
  before the app relaunches on Windows; one that is only unavailable now opens on Windows for one
  launch. Without WSL installed, the shell starts its Windows server.
- **The Linux runtime is built on Linux.** The WSL backend runs the Linux x64 CLI archive (the
  `devbench` executable with its libatomic, RUNPATH set with patchelf; `--without-client`, since
  the primary serves the page, which halves it), installed into
  `$DEVBENCH_HOME/wsl-runtime` in the distro and verified by its SHA-256. `pnpm build:tauri` takes
  it from `DEVBENCH_DESKTOP_WSL_RUNTIME`, as the Electron build did, and the release workflow
  builds it in a Linux job. Development uses the one in `apps/desktop-tauri/resources` if a build
  left it there, else the mounted server tree with the distro's own Node.
- **Dropped files get their paths from WebView2.** Chromium does not tell a page where a dropped
  `File` lives, but WebView2 tells the host when the page posts the `File` with
  `chrome.webview.postMessageWithAdditionalObjects` (`ICoreWebView2File`). The bridge does that for
  `getPathForFile`, which is asynchronous for that reason, and the shell answers through an event,
  only for the app's own top-level page. Tauri's own drop handler stays off: it would take drops
  away from the page, and with them the image attachments the composer reads from the `File`s.
- **Zoom is the shell's, in the Electron shell's steps.** WebView2's own zoom keys change a
  temporary zoom that a reload throws away, so they are off. The bridge takes Ctrl+=, Ctrl+-,
  Ctrl+0 (with the keypad) and Ctrl+wheel when the page leaves them alone, the shell steps half a
  Chromium zoom level as the Electron menu does, sets it as the webview's zoom and keeps it in
  `<state dir>/desktop-window-zoom`.
- **Notifications are the shell's own toasts.** The notification plugin cannot remove or replace
  a toast and waits for each click on a thread of its own, so the shell sends WinRT toasts itself,
  tagged with a random id from the bridge: `close()` removes one, a tag replaces it, and a click
  reveals the window and fires the page's `click`, which opens the thread. A click is reported
  only while the toast is on screen (in-process activation, as in the Electron shell), so a toast
  that asks for interaction is a reminder with the system's Dismiss button, which stays on screen.
  Installed builds send toasts under the bundle identifier, which the installer puts on the Start
  menu shortcut as its AppUserModelID; development builds have no shortcut and use PowerShell's.
- **The Electron menu's shortcuts come from the bridge.** Windows has no menu bar here, so the
  bridge gives the shortcuts the Electron menu had and the web app does not bind: Ctrl+, (settings),
  F11, Ctrl+M and zoom, each only when the page left the key alone, as a menu accelerator does.
  The quit shortcut is the Electron shell's handler (`QuitHold` in `packages/desktop-core`), fed by
  keyboard events the bridge catches before the page; a held quit makes the window transparent
  while it keeps the focus, so the key's repeats reach no other program. WebView2 handles reload
  and the edit commands, and DevTools in development builds.
- **Files leave the app as the shell's data object.** `startFileDrag` checks what the Electron shell
  checks (the environment is the one the local server reports as this computer's, and the path is
  absolute and readable) and hands Explorer's own data object for the file to an OLE drag on the
  UI thread, copy and link only, so a drop never moves a file out of a project.
- **The app's own origin reads the clipboard without asking.** WebView2 prompts before
  `navigator.clipboard.readText`, which the terminal's paste and the edit menu use. The shell
  allows that one permission while the window shows an app origin; Chromium already refuses
  clipboard reads from cross-origin frames the page does not delegate them to.

## Browser tabs

Browser tabs in the Tauri app stream from the server's headless browser, as on the web. The shell
does not embed a browser of its own, unlike the Electron shell's `<webview>` tags.

Tauri 2 can put a second WebView2 inside the window (`Window::add_child` behind the `unstable`
feature), and most of what the `preview` bridge needs is there: navigation and title events,
`on_download` to refuse downloads, a `data_directory` that gives the guest its own WebView2
browser process and profile (no shared cookies or storage), and through `with_webview` the
`ICoreWebView2` for history, favicons and in-process CDP (`CallDevToolsProtocolMethod`), which
needs no debugging port. Isolation is possible but not free: Tauri injects its IPC script into
every webview it creates, so the guest has `__TAURI_INTERNALS__` and only the grant keeps it out,
and a grant matches a webview through its window label as well as its own
(`ipc/authority.rs`). The bridge grant would have to name the main webview, the guest would have
to be kept off the app's origins, and `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` (process-wide) must
not carry a debugging port.

It is not done because of what the guest would look like, not because of security:

- **Nothing draws over a child webview.** It is a native surface above the app's page. Menus,
  pickers, dialogs and toasts that overlap the browser pane, the floating preview over chat,
  rounded corners and the scaled device viewports all depend on the browser being part of the
  page, as the `<webview>` tag and the streamed canvas are. Hiding the guest whenever an overlay
  opens would touch every overlay in the app.
- **The port is large.** The CDP relay is plain TypeScript and could run in the desktop host
  over WebView2's in-process CDP, but the Electron tab manager and browser host (several
  thousand lines) are written against `webContents` and its debugger, and the web side's
  `<webview>` component would become a rectangle the shell follows. All of it would sit on an
  `unstable` Tauri feature.

The server browser already does what the shell would: agents drive it through the `preview_*`
tools, the person types, pastes, picks files and saves downloads through the stream, and the
page never runs in the app's WebView2. What the Tauri app lacks next to Electron is the same as on
the web: find in page, the element picker and annotations, and the preview tunnel for remote
environments (their tabs stream from their own server). Revisit if Tauri can composite a child
webview into the page or these features need a local browser.

## Bridge coverage

Methods the web app checks before offering a feature return "not available" answers it already
handles in browsers: empty lists, a disabled state, or a rejected promise for actions.

| Area                                  | Methods                                                                                                                                                                                                                                            | State                                      |
| ------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------ |
| Local environment                     | `getLocalEnvironmentBootstraps`, `getLocalEnvironmentBearerToken`, `getLocalEnvironmentEnabled`, `getDatabaseMigrationProgress`, `getHostEnvironmentId`                                                                                            | Implemented                                |
| Persistence                           | `getClientSettings`, `setClientSettings`, `getConnectionCatalog`, `setConnectionCatalog` (with an SSH tunnel claim through the host)                                                                                                               | Implemented                                |
| Platform and branding                 | `getClientPlatform`, `getAppBranding`, `getSystemLocale`, `getPreferredSystemLanguages`                                                                                                                                                            | Implemented                                |
| Dialogs and links                     | `pickFolder`, `pickProjectFavicon`, `pickThemeFiles`, `openExternal` (http, https, mailto only)                                                                                                                                                    | Implemented                                |
| Window                                | `setTheme`, `revealWindow`, `getWindowFullscreenState`, `onWindowFullscreenStateChange`, `getWindowZoomFactor` (kept across launches)                                                                                                              | Implemented                                |
| Keyboard                              | `onQuitShortcut` (Ctrl+Q with the quit confirmation setting), `onMenuAction` (Ctrl+, opens settings); F11, Ctrl+M and zoom from the bridge                                                                                                         | Implemented                                |
| Notifications                         | `setNotificationBadge` (taskbar overlay), `onNotificationBadgeClear`; web `Notification` as Windows toasts, a click opens the thread                                                                                                               | Implemented                                |
| Updates                               | `getUpdateState`, `checkForUpdate`, `downloadUpdate`, `installUpdate`, `onUpdateState`, `setUpdateChannel` (Stable and Nightly, with a switch's floor)                                                                                             | Implemented; off in development builds     |
| App links                             | `webLinks.setReady`, `webLinks.onOpen` (`devbench://` and web links from the OS)                                                                                                                                                                   | Implemented                                |
| Context menus, paste                  | `showContextMenu` (resolves `null`; the web app draws its own menus), `pasteAsText`                                                                                                                                                                | Implemented                                |
| SSH environments                      | `discoverSshHosts`, `resolveSshHost`, `ensureSshEnvironment`, `fetchSshEnvironmentDescriptor`, `bootstrapSshBearerSession`, `fetchSshSessionState`, `releaseSshTunnelClaim`, `disconnectSshEnvironment`, `resolveSshPasswordPrompt`, prompt events | Implemented (host)                         |
| WSL                                   | `getWslState`, `setWslBackendEnabled`, `setWslDistro`, `setWslOnly` (relaunches), WSL entries in `getLocalEnvironmentBootstraps`, `toLocalBackendPath`, `pickFolder` for WSL environments                                                          | Implemented (host)                         |
| Network access                        | `getServerExposureState`, `getAdvertisedEndpoints`, `setServerExposureMode`, `setTailscaleServeEnabled`                                                                                                                                            | Implemented (host)                         |
| Embedded browser                      | `preview` is absent; tabs stream from the server's browser as on the web, see [Browser tabs](#browser-tabs)                                                                                                                                        | Not planned for now                        |
| Turning off the local environment     | `setLocalEnvironmentEnabled` (relaunches)                                                                                                                                                                                                          | Implemented (host)                         |
| Provider sign-in through the app      | `receiveProviderAuthCallback`, `cancelProviderAuthCallback` (loopback callback as in Electron)                                                                                                                                                     | Implemented (host)                         |
| CLI command, drag-out, media, editors | `cliCommand.*` and `probeRemoteEditors` (host), `readMedia` (shell, without the page's cookies); `startFileDrag` (OLE drag), `getPathForFile` (WebView2's file paths)                                                                              | Implemented                                |
| macOS only                            | `openSystemSettings`, `checkSystemPermission` (false), `appleSpeech` (absent)                                                                                                                                                                      | Not planned on Windows                     |
| No equivalent needed                  | `onTrackpadScrollBegin/End` (macOS trackpads), `appActivation.*` (no-ops)                                                                                                                                                                          | Pending where the Electron shell has a use |

## Traps

- `DEVBENCH_WSL_HOME` (an absolute Linux path) replaces the DEVBENCH_HOME the distro's login
  shell exports for the WSL backend and its runtime cache; without either it is `~/.devbench`
  in the distro. Point it at a temporary directory when testing so the distro's own DevBench
  state stays untouched.
- The desktop host reads `desktop-settings.json` only when it starts (`appSettings.load`); until
  then its services see the defaults, and a change saved before would write them over the file.
- The recovery screens' strings live in `apps/desktop-tauri/src/i18n`. After changing them, run
  `vp run i18n:generate` in `apps/desktop-tauri` and translate the new keys in every locale;
  strings the Electron catalog already has keep their keys, so their translations can be copied.
- The host's stdout is the protocol. It routes Effect's loggers and `console.log` to stderr at
  startup; anything else that prints to stdout breaks the connection.
- Turning the local environment on or off restarts the app. Under `vp run dev:tauri` the
  restarted app outlives `tauri dev`, which stops the Vite server, so restart the dev launcher.

- Initialization scripts run before the document has an `<html>` element; anything that touches
  the DOM waits for it.
- A message the page posts with `chrome.webview` must be a string. Tauri's handler, registered
  first, fails on any other message, and WebView2 then calls no later handler. Tauri also reads
  the string as a command and logs a "missing field `cmd`" error in the page's console for each
  file path request; that error is expected.
- Toasts do not pop up while Windows' Do not disturb is on; they go straight to the notification
  center, where a click is not reported back to the running app.
- `reqwest` is built without a TLS provider (the updater picks one), so the shell installs the
  `ring` provider before it creates any HTTP client.
- `tauri dev` watches `src-tauri` only. After changing `src/`, rebuild the bridge (`vp pack`) and
  touch `src-tauri/build.rs`, or restart `vp run dev:tauri`, which does both.
- After changing the grant, check it by hand: start the app with WebView2 remote debugging (see
  the [development runbook](../operations/00_development.md#tauri-desktop-shell)), serve any page
  on another loopback port, add it to the app as an iframe, and call
  `window.__TAURI_INTERNALS__.invoke("local_bearer_token")` from both frames over the DevTools
  protocol. The app's page must get the token and the framed page "not allowed".
