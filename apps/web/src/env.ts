// Preload installs desktopBridge before web code runs, so module-load detection is reliable.
export const isElectron = typeof window !== "undefined" && window.desktopBridge !== undefined;

/** Whether the desktop shell has its own embedded browser; without one, tabs stream from the server. */
export const hasDesktopPreview =
  typeof window !== "undefined" && window.desktopBridge?.preview !== undefined;
