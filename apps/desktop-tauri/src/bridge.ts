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
import { ClientSettingsSchema } from "@devbench/contracts/settings";
import { PROJECT_FAVICON_EXTENSIONS } from "@devbench/shared/projectFavicon";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

import { installWindowChrome, type WindowAction } from "./windowChrome.ts";

interface DesktopShellConfig {
  readonly platform: string;
  readonly appOrigins: readonly string[];
  readonly branding: DesktopAppBranding;
  readonly systemLocale: string | null;
  readonly preferredLanguages: readonly string[];
  readonly localEnvironment: DesktopEnvironmentBootstrap;
  readonly frameless: boolean;
  readonly localEnvironmentEnabled: boolean;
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
/** Matches `WSL_INSTANCE_ID_PREFIX` in `@devbench/desktop-core/DesktopLocalBackends`. */
const WSL_ENVIRONMENT_PREFIX = "wsl:";
/** Their bootstrap tokens rotate, so a copy older than this is read again when the page asks. */
const LOCAL_ENVIRONMENTS_MAX_AGE_MS = 60_000;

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

function notAvailable(feature: string): Error {
  return new Error(`${feature} is not available in this desktop app yet.`);
}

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

/** Web notifications go through the OS notification service; clicks are not reported back. */
function installNotifications(): void {
  class DesktopNotification extends EventTarget {
    static readonly permission: NotificationPermission = "granted";
    static requestPermission(): Promise<NotificationPermission> {
      return Promise.resolve("granted");
    }
    readonly title: string;
    readonly body: string;
    onclick: ((event: Event) => void) | null = null;
    onclose: ((event: Event) => void) | null = null;
    onerror: ((event: Event) => void) | null = null;
    onshow: ((event: Event) => void) | null = null;
    constructor(title: string, options?: NotificationOptions) {
      super();
      this.title = title;
      this.body = options?.body ?? "";
      void invoke("plugin:notification|notify", {
        options: { title, body: this.body },
      }).catch(() => undefined);
    }
    close(): void {}
  }
  Object.defineProperty(window, "Notification", {
    configurable: true,
    writable: true,
    value: DesktopNotification,
  });
}

/**
 * The page reads its local environments synchronously and polls them, so the bridge answers from
 * a copy: the host sends one whenever the WSL backend starts, stops or becomes ready, and a read
 * of an old copy fetches a fresh one for the next read.
 */
function trackSecondaryEnvironments(): () => readonly DesktopEnvironmentBootstrap[] {
  let environments: readonly DesktopEnvironmentBootstrap[] = [];
  let receivedAt = 0;
  let refreshing = false;
  const accept = (next: readonly DesktopEnvironmentBootstrap[]) => {
    environments = next;
    receivedAt = performance.now();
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
  const secondaryEnvironments = config.localEnvironmentEnabled
    ? trackSecondaryEnvironments()
    : () => [];
  let fullscreen = false;
  const fullscreenListeners = new Set<(fullscreen: boolean) => void>();
  const readWindowState = () => invoke<{ maximized: boolean; fullscreen: boolean }>("window_state");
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
    // WebView2 does not expose the paths of dropped files.
    getPathForFile: () => "",
    getClientPlatform: () => config.platform,
    setNotificationBadge: (badge) =>
      invoke("set_notification_badge", { count: badge.count, image: badge.image }),
    onNotificationBadgeClear: (listener) => subscribe(BADGE_CLEAR_EVENT, () => listener()),
    onTrackpadScrollBegin: noSubscription,
    onTrackpadScrollEnd: noSubscription,
    revealWindow: () => invoke("reveal_window"),
    getSystemLocale: () => config.systemLocale,
    getPreferredSystemLanguages: () => config.preferredLanguages,
    getLocalEnvironmentBootstraps: () =>
      config.localEnvironmentEnabled ? [config.localEnvironment, ...secondaryEnvironments()] : [],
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
      if (target === undefined || !target.startsWith(WSL_ENVIRONMENT_PREFIX)) {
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
      backendId === config.localEnvironment.id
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
    startFileDrag: () => Promise.resolve(false),
    openExternal: (url) => invoke<boolean>("open_external", { url }),
    readMedia,
    openSystemSettings: () => Promise.resolve(false),
    checkSystemPermission: () => Promise.resolve(false),
    probeRemoteEditors: () => hostCall<readonly EditorId[]>("editors.probeRemote"),
    pasteAsText: async () => {
      const text = await navigator.clipboard.readText();
      // execCommand is the only way to insert text that the editor's undo history keeps.
      document.execCommand("insertText", false, text);
    },
    onMenuAction: noSubscription,
    onQuitShortcut: noSubscription,
    getWindowFullscreenState: () => fullscreen,
    onWindowFullscreenStateChange: (listener) => {
      fullscreenListeners.add(listener);
      return () => fullscreenListeners.delete(listener);
    },
    getWindowZoomFactor: () => 1,
    getUpdateState: () => invoke<DesktopUpdateState>("update_get_state"),
    setUpdateChannel: async (channel) => {
      if (channel !== "latest") throw notAvailable("The nightly update channel");
      return invoke<DesktopUpdateState>("update_get_state");
    },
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
  installNotifications();
  shellWindow.desktopBridge = createBridge(config);
}
