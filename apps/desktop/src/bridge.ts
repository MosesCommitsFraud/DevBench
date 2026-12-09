/**
 * `window.desktopBridge` for the Tauri shell, injected into the app's own origins before any app
 * script; `window.__DEVBENCH_DESKTOP__` carries what synchronous methods return. Missing features
 * answer as the web app already handles: empty lists, "not available" states, rejected actions.
 */
import type {
  DesktopSshPasswordPromptCancelledType,
  AdvertisedEndpoint,
  AuthAccessTokenResult,
  AuthSessionState,
  DesktopAppBranding,
  DesktopBridge,
  DesktopCliCommandState,
  DesktopDiscoveredSshHost,
  DesktopEnvironmentBootstrap,
  DesktopMediaRead,
  DesktopServerExposureState,
  DesktopSshEnvironmentBootstrap,
  DesktopSshEnvironmentTarget,
  DesktopSshPasswordPromptRequest,
  DesktopUpdateActionResult,
  DesktopUpdateCheckResult,
  DesktopUpdateState,
  DesktopWslState,
  EditorId,
  ExecutionEnvironmentDescriptor,
  PickedThemeFile,
} from "@devbench/contracts";
import { ClientSettingsSchema, DEFAULT_CLIENT_SETTINGS } from "@devbench/contracts/settings";
import { PROJECT_FAVICON_EXTENSIONS } from "@devbench/shared/projectFavicon";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

import { installNotifications } from "./notifications.ts";
import { installShortcuts } from "./shortcuts.ts";
import { installWindowChrome, type WindowAction } from "./windowChrome.ts";

interface DesktopShellConfig {
  readonly platform: string;
  readonly appOrigins: readonly string[];
  readonly branding: DesktopAppBranding;
  readonly systemLocale: string | null;
  readonly preferredLanguages: readonly string[];
  readonly localEnvironment: DesktopEnvironmentBootstrap;
  readonly frameless: boolean;
  /** The window shows one machine's screen, which keeps the app's shortcuts for the machine. */
  readonly screenWindow: boolean;
  readonly localEnvironmentEnabled: boolean;
  /** WSL-only mode: the primary may run in WSL, named in the URL the shell opens. */
  readonly wslPrimaryRequested: boolean;
  readonly zoomFactor: number;
}

interface DesktopShellWindow {
  __DEVBENCH_DESKTOP__?: DesktopShellConfig;
  desktopBridge?: DesktopBridge;
}

const WEB_LINK_EVENT = "devbench://web-link";
const BADGE_CLEAR_EVENT = "devbench://notification-badge-clear";
const UPDATE_STATE_EVENT = "devbench://update-state";
const RESIZE_EVENT = "tauri://resize";
const SSH_PASSWORD_PROMPT_EVENT = "devbench://ssh-password-prompt";
const SSH_PASSWORD_PROMPT_SETTLED_EVENT = "devbench://ssh-password-prompt-settled";
const LOCAL_ENVIRONMENTS_EVENT = "devbench://local-environments";
const NOTIFICATION_CLICK_EVENT = "devbench://notification-click";
const ZOOM_EVENT = "devbench://zoom-factor";
const FILE_PATHS_EVENT = "devbench://file-paths";
/** A path request the shell has not answered by then gets no path. */
const FILE_PATH_TIMEOUT_MS = 5_000;
/** Matches `WSL_INSTANCE_ID_PREFIX` in `@devbench/desktop-core/DesktopLocalBackends`. */
const WSL_ENVIRONMENT_PREFIX = "wsl:";
/** Their bootstrap tokens rotate, so a copy older than this is read again when the page asks. */
const LOCAL_ENVIRONMENTS_MAX_AGE_MS = 60_000;
/** Matches `WSL_PRIMARY_PARAM` in `src-tauri/src/startup.rs`. */
const WSL_PRIMARY_PARAM = "devbenchWslPrimary";
const WSL_PRIMARY_STORAGE_KEY = "devbench:desktop-wsl-primary";
const PRIMARY_ENVIRONMENT_ID = "primary";

const decodeClientSettings = Schema.decodeUnknownOption(ClientSettingsSchema);
const encodeClientSettings = Schema.encodeSync(ClientSettingsSchema);

function subscribe<T>(event: string, listener: (payload: T) => void): () => void {
  let disposed = false;
  let unlisten: (() => void) | undefined;
  void listen<T>(event, (message) => listener(message.payload)).then((stop) => {
    if (disposed) stop();
    else unlisten = stop;
  });
  return () => {
    disposed = true;
    unlisten?.();
  };
}

const noSubscription = () => () => {};

// Importing the constant would bundle all of the contracts into the injected script.
const SSH_PASSWORD_PROMPT_CANCELLED: typeof DesktopSshPasswordPromptCancelledType =
  "ssh-password-prompt-cancelled";

/** The desktop host answers with a message string; the web app reads errors' messages. */
async function hostCall<T>(method: string, params?: unknown): Promise<T> {
  try {
    return await invoke<T>("host_call", { method, params: params ?? null });
  } catch (cause) {
    throw new Error(typeof cause === "string" ? cause : String(cause), { cause });
  }
}

function unwrapEnsureSshEnvironmentResult(result: unknown) {
  if (
    typeof result === "object" &&
    result !== null &&
    "type" in result &&
    result.type === SSH_PASSWORD_PROMPT_CANCELLED
  ) {
    throw new Error(
      "message" in result && typeof result.message === "string"
        ? result.message
        : "SSH authentication cancelled.",
    );
  }
  return result as DesktopSshEnvironmentBootstrap;
}

/** `read_media` answers with a length-prefixed JSON head (status, type) and then the body. */
async function readMedia(url: string): Promise<DesktopMediaRead | null> {
  let bytes: ArrayBuffer;
  try {
    bytes = await invoke<ArrayBuffer>("read_media", { url });
  } catch {
    return null;
  }
  const view = new DataView(bytes);
  const headLength = view.getUint32(0);
  const head = JSON.parse(new TextDecoder().decode(new Uint8Array(bytes, 4, headLength))) as {
    status: number;
    mimeType: string;
  };
  return {
    status: head.status,
    mimeType: head.mimeType,
    data: new Uint8Array(bytes, 4 + headLength),
  };
}

function parseClientSettings(document: string | null) {
  if (document === null) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(document);
  } catch {
    return null;
  }
  // Older documents wrap the settings; select the shape before validating.
  const value =
    typeof parsed === "object" && parsed !== null && Object.hasOwn(parsed, "settings")
      ? (parsed as { settings: unknown }).settings
      : parsed;
  return Option.getOrNull(decodeClientSettings(value));
}

interface WebView2Host {
  readonly chrome?: {
    readonly webview?: {
      readonly postMessageWithAdditionalObjects?: (
        message: unknown,
        additionalObjects: ArrayLike<unknown>,
      ) => void;
    };
  };
}

/**
 * WebView2 tells the host which file a dropped `File` is when the page posts it as an
 * additional object; the shell answers with the paths, which it accepts from this page only.
 */
function trackFilePaths(): (file: File) => Promise<string> {
  const pending = new Map<number, (paths: readonly string[]) => void>();
  let nextId = 1;
  subscribe<{ id: number; paths: readonly string[] }>(FILE_PATHS_EVENT, ({ id, paths }) => {
    pending.get(id)?.(paths);
  });
  return (file) =>
    new Promise((resolve) => {
      const webview = (window as WebView2Host).chrome?.webview;
      if (webview?.postMessageWithAdditionalObjects === undefined) {
        resolve("");
        return;
      }
      const id = nextId++;
      const settle = (path: string) => {
        window.clearTimeout(timeout);
        pending.delete(id);
        resolve(path);
      };
      const timeout = window.setTimeout(() => settle(""), FILE_PATH_TIMEOUT_MS);
      pending.set(id, (paths) => settle(paths[0] ?? ""));
      try {
        // A string, which the shell's handler can receive; see `webview.rs`.
        webview.postMessageWithAdditionalObjects(JSON.stringify({ devbenchFilePaths: id }), [file]);
      } catch {
        settle("");
      }
    });
}

/**
 * The shell zooms on the bridge's shortcuts, keeps the factor across launches and reports
 * changes. The web app reads it on `resize`, which may come before the report, so a change is
 * followed by another `resize`.
 */
function trackZoom(initial: number, current: Promise<number>): () => number {
  let zoom = initial;
  const accept = (next: number) => {
    if (next === zoom) return;
    zoom = next;
    window.dispatchEvent(new Event("resize"));
  };
  subscribe<number>(ZOOM_EVENT, accept);
  void current.then(accept, () => undefined);
  return () => zoom;
}

function parseWslPrimary(text: string | null): DesktopEnvironmentBootstrap | null {
  if (text === null) return null;
  try {
    const value = JSON.parse(text) as Partial<DesktopEnvironmentBootstrap> | null;
    return value?.id === PRIMARY_ENVIRONMENT_ID &&
      typeof value.label === "string" &&
      typeof value.httpBaseUrl === "string" &&
      typeof value.wsBaseUrl === "string"
      ? {
          id: value.id,
          label: value.label,
          runningDistro: value.runningDistro ?? null,
          httpBaseUrl: value.httpBaseUrl,
          wsBaseUrl: value.wsBaseUrl,
        }
      : null;
  } catch {
    return null;
  }
}

/**
 * The WSL primary of a WSL-only launch. The page reads its primary synchronously before the
 * host can answer, so the shell names it in the URL it opens; it is kept for reloads and taken
 * out of the URL before the app reads it.
 */
function takeWslPrimary(requested: boolean): DesktopEnvironmentBootstrap | null {
  if (!requested) return null;
  const url = new URL(window.location.href);
  const named = url.searchParams.get(WSL_PRIMARY_PARAM);
  if (named !== null) {
    sessionStorage.setItem(WSL_PRIMARY_STORAGE_KEY, named);
    url.searchParams.delete(WSL_PRIMARY_PARAM);
    window.history.replaceState(window.history.state, "", url.href);
  }
  return parseWslPrimary(named ?? sessionStorage.getItem(WSL_PRIMARY_STORAGE_KEY));
}

/**
 * The page reads its local environments synchronously and polls them, so the bridge answers from
 * a copy: the host sends one whenever a WSL backend starts, stops or becomes ready, and a read
 * of an old copy fetches a fresh one for the next read. A WSL primary that comes back at another
 * address reloads the page, which reads its primary only when it loads.
 */
function trackLocalEnvironments(
  wslPrimary: DesktopEnvironmentBootstrap | null,
): () => readonly DesktopEnvironmentBootstrap[] {
  let environments: readonly DesktopEnvironmentBootstrap[] = [];
  let receivedAt = 0;
  let refreshing = false;
  const accept = (next: readonly DesktopEnvironmentBootstrap[]) => {
    environments = next;
    receivedAt = performance.now();
    const primary = next.find((entry) => entry.id === PRIMARY_ENVIRONMENT_ID);
    if (
      wslPrimary !== null &&
      primary?.httpBaseUrl != null &&
      primary.wsBaseUrl != null &&
      primary.httpBaseUrl !== wslPrimary.httpBaseUrl
    ) {
      sessionStorage.setItem(
        WSL_PRIMARY_STORAGE_KEY,
        JSON.stringify({ ...primary, bootstrapToken: undefined }),
      );
      window.location.reload();
    }
  };
  const refresh = () => {
    if (refreshing) return;
    refreshing = true;
    void hostCall<readonly DesktopEnvironmentBootstrap[]>("localEnvironments.list")
      .then(accept, () => undefined)
      .finally(() => {
        refreshing = false;
      });
  };
  subscribe<readonly DesktopEnvironmentBootstrap[]>(LOCAL_ENVIRONMENTS_EVENT, accept);
  refresh();
  return () => {
    if (performance.now() - receivedAt > LOCAL_ENVIRONMENTS_MAX_AGE_MS) refresh();
    return environments;
  };
}

function createBridge(config: DesktopShellConfig): DesktopBridge {
  const wslPrimary = takeWslPrimary(config.localEnvironmentEnabled && config.wslPrimaryRequested);
  const trackedEnvironments = config.localEnvironmentEnabled
    ? trackLocalEnvironments(wslPrimary)
    : () => [];
  // The host's copy of the WSL primary carries its current bootstrap token.
  const primaryEnvironment = (tracked: readonly DesktopEnvironmentBootstrap[]) =>
    wslPrimary === null
      ? config.localEnvironment
      : (tracked.find(
          (entry) => entry.id === PRIMARY_ENVIRONMENT_ID && entry.httpBaseUrl !== null,
        ) ?? wslPrimary);
  let fullscreen = false;
  const fullscreenListeners = new Set<(fullscreen: boolean) => void>();
  const readWindowState = () =>
    invoke<{ maximized: boolean; fullscreen: boolean; zoom: number }>("window_state");
  const syncFullscreen = () => {
    void readWindowState()
      .then((state) => {
        if (state.fullscreen === fullscreen) return;
        fullscreen = state.fullscreen;
        for (const listener of fullscreenListeners) listener(fullscreen);
      })
      .catch(() => undefined);
  };
  subscribe(RESIZE_EVENT, syncFullscreen);
  syncFullscreen();
  const getPathForFile = trackFilePaths();
  const getWindowZoomFactor = trackZoom(
    config.zoomFactor,
    readWindowState().then((state) => state.zoom),
  );
  const shortcuts = installShortcuts({
    platform: config.platform,
    fullscreenOnly: config.screenWindow,
    quitMode: async () =>
      (
        parseClientSettings(await invoke<string | null>("client_settings_get")) ??
        DEFAULT_CLIENT_SETTINGS
      ).confirmQuit,
    concealWindow: () => void invoke("window_control", { action: "conceal" }),
    quit: () => void invoke("app_quit"),
    toggleFullscreen: () => void invoke("window_control", { action: "toggle-fullscreen" }),
    minimize: () => void invoke("window_control", { action: "minimize" }),
    zoom: (direction) => void invoke("window_zoom", { direction }),
  });

  if (config.frameless) {
    installWindowChrome({
      control: (action: WindowAction) => invoke("window_control", { action }),
      readState: readWindowState,
      onResize: (listener) => {
        subscribe(RESIZE_EVENT, listener);
      },
    });
  }

  return {
    getAppBranding: () => config.branding,
    getDatabaseMigrationProgress: () => invoke("migration_progress"),
    getPathForFile,
    getClientPlatform: () => config.platform,
    setNotificationBadge: (badge) =>
      invoke("set_notification_badge", { count: badge.count, image: badge.image }),
    onNotificationBadgeClear: (listener) => subscribe(BADGE_CLEAR_EVENT, () => listener()),
    onTrackpadScrollBegin: noSubscription,
    onTrackpadScrollEnd: noSubscription,
    openScreenWindow: (path, title) => invoke("open_screen_window", { path, title }),
    toggleFullscreen: () => invoke("window_control", { action: "toggle-fullscreen" }),
    revealWindow: () => invoke("reveal_window"),
    getSystemLocale: () => config.systemLocale,
    getPreferredSystemLanguages: () => config.preferredLanguages,
    getLocalEnvironmentBootstraps: () => {
      if (!config.localEnvironmentEnabled) return [];
      const tracked = trackedEnvironments();
      return [
        primaryEnvironment(tracked),
        ...tracked.filter((entry) => entry.id !== PRIMARY_ENVIRONMENT_ID),
      ];
    },
    getHostEnvironmentId: () => hostCall<string | null>("localEnvironments.hostEnvironmentId"),
    getLocalEnvironmentEnabled: () => config.localEnvironmentEnabled,
    // The app relaunches when this changes, as the page's local environment is fixed.
    setLocalEnvironmentEnabled: (enabled) => hostCall("localEnvironment.setEnabled", enabled),
    getLocalEnvironmentBearerToken: () =>
      config.localEnvironmentEnabled
        ? invoke<string>("local_bearer_token")
        : Promise.reject(new Error("The local environment is off.")),
    getClientSettings: async () =>
      parseClientSettings(await invoke<string | null>("client_settings_get")),
    setClientSettings: (settings) =>
      invoke("client_settings_set", {
        document: JSON.stringify(encodeClientSettings(settings), null, 2),
      }),
    getConnectionCatalog: () => invoke<string | null>("connection_catalog_get"),
    setConnectionCatalog: (catalog, sshTunnelClaim) =>
      invoke<boolean>("connection_catalog_set", {
        catalog,
        sshTunnelClaim: sshTunnelClaim ?? null,
      }),
    discoverSshHosts: () => hostCall<readonly DesktopDiscoveredSshHost[]>("ssh.discoverHosts"),
    resolveSshHost: (alias) => hostCall<DesktopSshEnvironmentTarget>("ssh.resolveHost", alias),
    ensureSshEnvironment: async (target, options) =>
      unwrapEnsureSshEnvironmentResult(
        await hostCall("ssh.ensureEnvironment", {
          target,
          ...(options === undefined ? {} : { options }),
        }),
      ),
    releaseSshTunnelClaim: (claim) => hostCall("ssh.releaseTunnelClaim", claim),
    disconnectSshEnvironment: (target) => hostCall("ssh.disconnectEnvironment", target),
    fetchSshEnvironmentDescriptor: (httpBaseUrl) =>
      hostCall<ExecutionEnvironmentDescriptor>("ssh.fetchEnvironmentDescriptor", { httpBaseUrl }),
    bootstrapSshBearerSession: (httpBaseUrl, credential) =>
      hostCall<AuthAccessTokenResult>("ssh.bootstrapBearerSession", { httpBaseUrl, credential }),
    fetchSshSessionState: (httpBaseUrl, bearerToken) =>
      hostCall<AuthSessionState>("ssh.fetchSessionState", { httpBaseUrl, bearerToken }),
    onSshPasswordPrompt: (listener) =>
      subscribe<DesktopSshPasswordPromptRequest>(SSH_PASSWORD_PROMPT_EVENT, listener),
    onSshPasswordPromptSettled: (listener) =>
      subscribe<string>(SSH_PASSWORD_PROMPT_SETTLED_EVENT, listener),
    resolveSshPasswordPrompt: (requestId, password) =>
      hostCall("ssh.resolvePasswordPrompt", { requestId, password }),
    getServerExposureState: () => hostCall<DesktopServerExposureState>("exposure.getState"),
    setServerExposureMode: (mode) => hostCall<DesktopServerExposureState>("exposure.setMode", mode),
    setTailscaleServeEnabled: (input) =>
      hostCall<DesktopServerExposureState>("exposure.setTailscaleServeEnabled", input),
    getAdvertisedEndpoints: () =>
      hostCall<readonly AdvertisedEndpoint[]>("exposure.getAdvertisedEndpoints"),
    getWslState: () => hostCall<DesktopWslState>("wsl.getState"),
    setWslBackendEnabled: (enabled) => hostCall<DesktopWslState>("wsl.setBackendEnabled", enabled),
    setWslDistro: (distro) => hostCall<DesktopWslState>("wsl.setDistro", distro),
    setWslOnly: (enabled) => hostCall<DesktopWslState>("wsl.setOnly", enabled),
    pickFolder: async (options) => {
      const target = options?.targetEnvironmentId;
      const browsesWsl =
        target !== undefined &&
        (target.startsWith(WSL_ENVIRONMENT_PREFIX) ||
          (wslPrimary !== null && target === PRIMARY_ENVIRONMENT_ID));
      if (!browsesWsl) {
        return invoke<string | null>("pick_folder", { initialPath: options?.initialPath ?? null });
      }
      // A WSL environment browses the distro's files and gets the path as Linux sees it.
      const initialPath = await hostCall<string | null>("wsl.pickFolderDefaultPath", {
        targetEnvironmentId: target,
        ...(options === undefined ? {} : { options }),
      });
      const picked = await invoke<string | null>("pick_folder", { initialPath });
      if (picked === null) return null;
      const linuxPath = await hostCall<string | null>("wsl.toLinuxPath", {
        targetEnvironmentId: target,
        path: picked,
      });
      return linuxPath ?? picked;
    },
    toLocalBackendPath: (backendId, windowsPath) =>
      backendId === config.localEnvironment.id && wslPrimary === null
        ? Promise.resolve(windowsPath)
        : hostCall<string | null>("localEnvironments.toBackendPath", {
            backendId,
            path: windowsPath,
          }),
    pickProjectFavicon: (initialPath) =>
      invoke<string | null>("pick_file", {
        initialPath: initialPath ?? null,
        filterName: "Images",
        extensions: PROJECT_FAVICON_EXTENSIONS.map((extension) => extension.slice(1)),
      }),
    pickThemeFiles: () => invoke<PickedThemeFile[] | null>("pick_theme_files"),
    setTheme: (theme) => invoke("set_theme", { theme }),
    // Context menus are drawn by the web app itself.
    showContextMenu: () => Promise.resolve(null),
    receiveProviderAuthCallback: (authorizationUrl) =>
      hostCall<string>("providerAuth.receive", authorizationUrl),
    cancelProviderAuthCallback: (authorizationUrl) =>
      hostCall("providerAuth.cancel", authorizationUrl),
    startFileDrag: ({ environmentId, path }) =>
      invoke<boolean>("start_file_drag", { environmentId, path }),
    openExternal: (url) => invoke<boolean>("open_external", { url }),
    readMedia,
    writeClipboardPng: (png) =>
      navigator.clipboard.write([
        new ClipboardItem({ "image/png": new Blob([new Uint8Array(png)], { type: "image/png" }) }),
      ]),
    openSystemSettings: () => Promise.resolve(false),
    checkSystemPermission: () => Promise.resolve(false),
    probeRemoteEditors: () => hostCall<readonly EditorId[]>("editors.probeRemote"),
    pasteAsText: async () => {
      const text = await navigator.clipboard.readText();
      // execCommand is the only way to insert text that the editor's undo history keeps.
      document.execCommand("insertText", false, text);
    },
    onMenuAction: shortcuts.onMenuAction,
    onQuitShortcut: shortcuts.onQuitShortcut,
    getWindowFullscreenState: () => fullscreen,
    onWindowFullscreenStateChange: (listener) => {
      fullscreenListeners.add(listener);
      return () => fullscreenListeners.delete(listener);
    },
    getWindowZoomFactor,
    getUpdateState: () => invoke<DesktopUpdateState>("update_get_state"),
    setUpdateChannel: (channel, minimumVersion) =>
      invoke<DesktopUpdateState>("update_set_channel", {
        channel,
        minimumVersion: minimumVersion ?? null,
      }),
    checkForUpdate: () => invoke<DesktopUpdateCheckResult>("update_check"),
    downloadUpdate: () => invoke<DesktopUpdateActionResult>("update_download"),
    installUpdate: (expectedVersion) =>
      invoke<DesktopUpdateActionResult>("update_install", {
        expectedVersion: expectedVersion ?? null,
      }),
    onUpdateState: (listener) => subscribe<DesktopUpdateState>(UPDATE_STATE_EVENT, listener),
    cliCommand: {
      getState: () => hostCall<DesktopCliCommandState>("cliCommand.getState"),
      install: () => hostCall<DesktopCliCommandState>("cliCommand.install"),
      uninstall: () => hostCall<DesktopCliCommandState>("cliCommand.uninstall"),
      addToPath: () => hostCall<DesktopCliCommandState>("cliCommand.addToPath"),
    },
    webLinks: {
      setReady: (ready) => invoke("web_links_set_ready", { ready }),
      onOpen: (listener) => subscribe<string>(WEB_LINK_EVENT, listener),
    },
    appActivation: {
      setReady: () => Promise.resolve(),
      complete: () => Promise.resolve(),
      onRequest: noSubscription,
    },
  };
}

const shellWindow = window as unknown as DesktopShellWindow;
const config = shellWindow.__DEVBENCH_DESKTOP__;
// Only the app's own top-level page gets the bridge, never a frame or a page the window was sent
// to by mistake. The shell also grants its commands to that one origin only.
if (
  config !== undefined &&
  window.top === window &&
  config.appOrigins.includes(window.location.origin)
) {
  installNotifications({
    show: (input) => invoke("notification_show", input),
    close: (id) => invoke("notification_close", { id }),
    onClick: (listener) => {
      subscribe<string>(NOTIFICATION_CLICK_EVENT, listener);
    },
  });
  shellWindow.desktopBridge = createBridge(config);
}
