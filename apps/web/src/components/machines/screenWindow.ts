import type { MachineDisplayTarget } from "./MachineDisplayDialog";

/** The route a screen's own window opens. */
const screenPath = (target: MachineDisplayTarget) =>
  `/screen/${encodeURIComponent(target.environmentId)}/${encodeURIComponent(target.machineId)}/${encodeURIComponent(target.vmId ?? "-")}`;

/** Shows a screen in a window of its own; false when the browser blocked it. */
export async function openScreenWindow(target: MachineDisplayTarget): Promise<boolean> {
  const path = screenPath(target);
  const bridge = window.desktopBridge;
  if (bridge) {
    await bridge.openScreenWindow(path, target.label);
    return true;
  }
  return window.open(path, path, "popup,width=1280,height=800") !== null;
}

/** Full screen for the whole window, or back. */
export async function toggleFullscreen(): Promise<void> {
  const bridge = window.desktopBridge;
  if (bridge) await bridge.toggleFullscreen();
  else if (document.fullscreenElement) await document.exitFullscreen();
  else await document.documentElement.requestFullscreen();
}
