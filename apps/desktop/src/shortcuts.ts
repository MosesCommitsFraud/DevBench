/**
 * The window's own shortcuts, which a native application menu and quit handler would give. WebView2 handles reload, edit commands and (in development) DevTools itself.
 */
import type { QuitConfirmationMode, QuitShortcutHintEvent } from "@devbench/contracts";
import { makeQuitShortcutHandler } from "@devbench/desktop-core/QuitHold";

export interface ShortcutHost {
  readonly platform: string;
  /** Only F11; every other key is for the machine whose screen the window shows. */
  readonly fullscreenOnly: boolean;
  readonly quitMode: () => Promise<QuitConfirmationMode>;
  readonly concealWindow: () => void;
  readonly quit: () => void;
  readonly toggleFullscreen: () => void;
  readonly minimize: () => void;
  readonly zoom: (direction: ZoomDirection) => void;
}

export type ZoomDirection = "in" | "out" | "reset";

export interface Shortcuts {
  readonly onMenuAction: (listener: (action: string) => void) => () => void;
  readonly onQuitShortcut: (listener: (event: QuitShortcutHintEvent) => void) => () => void;
}

function subscribers<T>() {
  const listeners = new Set<(value: T) => void>();
  return {
    emit: (value: T) => {
      for (const listener of listeners) listener(value);
    },
    subscribe: (listener: (value: T) => void) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}

type MenuCommand =
  | { readonly menuAction: string }
  | { readonly window: "toggle-fullscreen" | "minimize" }
  | { readonly zoom: ZoomDirection };

/**
 * Ctrl+wheel zooms one step per mouse wheel notch. A notch scrolls 100
 * CSS pixels at 100% and fewer as the page zooms in, down to 20 at the largest zoom; smaller
 * deltas come from touchpads and add up to a step.
 */
const WHEEL_NOTCH = 100;
const WHEEL_NOTCH_MIN = 20;

/** The menu accelerators the web app does not bind: settings, full screen, minimize and zoom. */
function menuCommand(event: KeyboardEvent): MenuCommand | null {
  if (event.altKey || event.metaKey) return null;
  if (event.key === "F11" && !event.ctrlKey && !event.shiftKey)
    return { window: "toggle-fullscreen" };
  if (!event.ctrlKey) return null;
  // The number row and the keypad; "+" is Shift+= on many layouts.
  if (event.key === "=" || event.key === "+") return { zoom: "in" };
  if (event.shiftKey) return null;
  if (event.key === "-") return { zoom: "out" };
  if (event.key === "0") return { zoom: "reset" };
  if (event.key === ",") return { menuAction: "open-settings" };
  if (event.key.toLowerCase() === "m") return { window: "minimize" };
  return null;
}

export function installShortcuts(host: ShortcutHost): Shortcuts {
  const menuActions = subscribers<string>();
  const quitHints = subscribers<QuitShortcutHintEvent>();
  const handleQuitKey = makeQuitShortcutHandler({
    platform: host.platform as NodeJS.Platform,
    getMode: host.quitMode,
    notify: quitHints.emit,
    concealWindow: host.concealWindow,
    quit: host.quit,
  });
  const onQuitKey = (event: KeyboardEvent) => {
    handleQuitKey(
      {
        // A handled quit key never reaches the page; stopping it here, first, keeps it so.
        preventDefault: () => {
          event.preventDefault();
          event.stopImmediatePropagation();
        },
      },
      {
        type: event.type === "keydown" ? "keyDown" : "keyUp",
        key: event.key,
        meta: event.metaKey,
        control: event.ctrlKey,
        alt: event.altKey,
        shift: event.shiftKey,
        isAutoRepeat: event.repeat,
      },
    );
  };
  if (host.fullscreenOnly) {
    window.addEventListener("keydown", (event) => {
      if (event.repeat || event.defaultPrevented || event.key !== "F11") return;
      event.preventDefault();
      host.toggleFullscreen();
    });
    return { onMenuAction: menuActions.subscribe, onQuitShortcut: quitHints.subscribe };
  }
  // Installed before any app script, so these capture listeners run before the page's.
  window.addEventListener("keydown", onQuitKey, true);
  window.addEventListener("keyup", onQuitKey, true);

  // Like menu accelerators, these act only when the page left the key alone.
  window.addEventListener("keydown", (event) => {
    const command = menuCommand(event);
    if (command === null || (event.repeat && !("zoom" in command))) return;
    window.setTimeout(() => {
      if (event.defaultPrevented) return;
      if ("menuAction" in command) menuActions.emit(command.menuAction);
      else if ("zoom" in command) host.zoom(command.zoom);
      else if (command.window === "toggle-fullscreen") host.toggleFullscreen();
      else host.minimize();
    });
  });
  // Runs after the page's element listeners, so a view that zooms itself keeps its wheel.
  let wheelDelta = 0;
  window.addEventListener(
    "wheel",
    (event) => {
      if (!event.ctrlKey || event.defaultPrevented) return;
      event.preventDefault();
      if (Math.abs(event.deltaY) >= WHEEL_NOTCH_MIN) {
        wheelDelta = 0;
        host.zoom(event.deltaY < 0 ? "in" : "out");
        return;
      }
      wheelDelta += event.deltaY;
      if (Math.abs(wheelDelta) < WHEEL_NOTCH) return;
      host.zoom(wheelDelta < 0 ? "in" : "out");
      wheelDelta = 0;
    },
    { passive: false },
  );

  return {
    onMenuAction: menuActions.subscribe,
    onQuitShortcut: quitHints.subscribe,
  };
}
