/**
 * `window.desktopBridge` for the Tauri shell. The window injects this script into the app's
 * own origins before any app script runs; `window.__DEVBENCH_DESKTOP__` carries what the
 * synchronous methods return. Features the shell does not offer yet answer the way the web
 * app already handles: empty lists, "not available" states, or a rejected promise for actions.
 */
import type {
  DesktopAppBranding,
  DesktopBridge,
  DesktopCliCommandState,
  DesktopEnvironmentBootstrap,
  DesktopServerExposureState,
  DesktopUpdateActionResult,
  DesktopUpdateCheckResult,
  DesktopUpdateState,
  DesktopWslState,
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
}

interface DesktopShellWindow {
  __DEVBENCH_DESKTOP__?: DesktopShellConfig;
  desktopBridge?: DesktopBridge;
}

const WEB_LINK_EVENT = "devbench://web-link";
const BADGE_CLEAR_EVENT = "devbench://notification-badge-clear";
const UPDATE_STATE_EVENT = "devbench://update-state";
const RESIZE_EVENT = "tauri://resize";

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

const WSL_UNAVAILABLE: DesktopWslState = {
  enabled: false,
  distro: null,
  available: false,
  wslOnly: false,
  distros: [],
  preflightError: null,
};

const LOCAL_ONLY_EXPOSURE: DesktopServerExposureState = {
  mode: "local-only",
  endpointUrl: null,
  advertisedHost: null,
  tailscaleServeEnabled: false,
  tailscaleServePort: 443,
};

const CLI_COMMAND_UNSUPPORTED: DesktopCliCommandState = {
  supported: false,
  installedPath: null,
  onPath: false,
  launcherPath: null,
};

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

function createBridge(config: DesktopShellConfig): DesktopBridge {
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
    getLocalEnvironmentBootstraps: () => [config.localEnvironment],
    getLocalEnvironmentEnabled: () => true,
    setLocalEnvironmentEnabled: () =>
      Promise.reject(notAvailable("Turning off the local environment")),
    getLocalEnvironmentBearerToken: () => invoke<string>("local_bearer_token"),
    getClientSettings: async () =>
      parseClientSettings(await invoke<string | null>("client_settings_get")),
    setClientSettings: (settings) =>
      invoke("client_settings_set", {
        document: JSON.stringify(encodeClientSettings(settings), null, 2),
      }),
    getConnectionCatalog: () => invoke<string | null>("connection_catalog_get"),
    setConnectionCatalog: (catalog) => invoke<boolean>("connection_catalog_set", { catalog }),
    discoverSshHosts: () => Promise.resolve([]),
    resolveSshHost: () => Promise.reject(notAvailable("SSH environments")),
    ensureSshEnvironment: () => Promise.reject(notAvailable("SSH environments")),
    releaseSshTunnelClaim: () => Promise.resolve(),
    disconnectSshEnvironment: () => Promise.resolve(),
    fetchSshEnvironmentDescriptor: () => Promise.reject(notAvailable("SSH environments")),
    bootstrapSshBearerSession: () => Promise.reject(notAvailable("SSH environments")),
    fetchSshSessionState: () => Promise.reject(notAvailable("SSH environments")),
    onSshPasswordPrompt: noSubscription,
    onSshPasswordPromptSettled: noSubscription,
    resolveSshPasswordPrompt: () => Promise.resolve(),
    getServerExposureState: () => Promise.resolve(LOCAL_ONLY_EXPOSURE),
    setServerExposureMode: () => Promise.reject(notAvailable("Network access")),
    setTailscaleServeEnabled: () => Promise.reject(notAvailable("Tailscale Serve")),
    getAdvertisedEndpoints: () => Promise.resolve([]),
    getWslState: () => Promise.resolve(WSL_UNAVAILABLE),
    setWslBackendEnabled: () => Promise.reject(notAvailable("WSL")),
    setWslDistro: () => Promise.reject(notAvailable("WSL")),
    setWslOnly: () => Promise.reject(notAvailable("WSL")),
    pickFolder: (options) =>
      invoke<string | null>("pick_folder", { initialPath: options?.initialPath ?? null }),
    toLocalBackendPath: (backendId, windowsPath) =>
      Promise.resolve(backendId === config.localEnvironment.id ? windowsPath : null),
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
    receiveProviderAuthCallback: () =>
      Promise.reject(notAvailable("Signing in through the desktop app")),
    cancelProviderAuthCallback: () => Promise.resolve(),
    startFileDrag: () => Promise.resolve(false),
    openExternal: (url) => invoke<boolean>("open_external", { url }),
    readMedia: () => Promise.resolve(null),
    openSystemSettings: () => Promise.resolve(false),
    checkSystemPermission: () => Promise.resolve(false),
    probeRemoteEditors: () => Promise.resolve([]),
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
      getState: () => Promise.resolve(CLI_COMMAND_UNSUPPORTED),
      install: () => Promise.resolve(CLI_COMMAND_UNSUPPORTED),
      uninstall: () => Promise.resolve(CLI_COMMAND_UNSUPPORTED),
      addToPath: () => Promise.resolve(CLI_COMMAND_UNSUPPORTED),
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
