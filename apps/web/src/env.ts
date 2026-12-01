// The desktop app installs desktopBridge before web code runs, so module-load detection is reliable.
export const isDesktopApp = typeof window !== "undefined" && window.desktopBridge !== undefined;
