/**
 * The frameless Windows window: caption buttons, dragging by the app's drag regions, and a
 * stand-in for `navigator.windowControlsOverlay`, which the web app reads to keep its top
 * bar clear of the buttons (Electron provides the real one through `titleBarOverlay`).
 */

// Matches the Electron shell's title bar overlay.
const TITLEBAR_HEIGHT = 40;
const BUTTON_WIDTH = 46;
const CONTROLS_WIDTH = BUTTON_WIDTH * 3;
const CONTROLS_ID = "devbench-window-controls";

export type WindowAction = "minimize" | "toggle-maximize" | "close" | "start-drag";

export interface WindowChromeHost {
  readonly control: (action: WindowAction) => Promise<void>;
  readonly readState: () => Promise<{ readonly maximized: boolean; readonly fullscreen: boolean }>;
  readonly onResize: (listener: () => void) => void;
}

const STYLE = `
html.wco {
  --native-titlebar-height: ${TITLEBAR_HEIGHT}px;
  --workspace-topbar-height: ${TITLEBAR_HEIGHT}px;
  --workspace-controls-top: 0px;
  --workspace-controls-left: 0.75rem;
  --workspace-controls-right: calc(${CONTROLS_WIDTH}px + 0.75rem);
  --workspace-native-controls-inset: calc(${CONTROLS_WIDTH}px + 0.75rem);
}
#${CONTROLS_ID} {
  position: fixed;
  top: 0;
  right: 0;
  z-index: 2147483647;
  display: flex;
  height: ${TITLEBAR_HEIGHT}px;
  color: #1f2937;
  font-family: "Segoe Fluent Icons", "Segoe MDL2 Assets", sans-serif;
  font-size: 10px;
  user-select: none;
  -webkit-app-region: no-drag;
}
html.dark #${CONTROLS_ID} { color: #f8fafc; }
#${CONTROLS_ID}[hidden] { display: none; }
#${CONTROLS_ID} button {
  all: unset;
  width: ${BUTTON_WIDTH}px;
  height: 100%;
  display: flex;
  align-items: center;
  justify-content: center;
  color: inherit;
  cursor: default;
}
#${CONTROLS_ID} button:hover { background: rgb(128 128 128 / 18%); }
#${CONTROLS_ID} button:active { background: rgb(128 128 128 / 28%); }
#${CONTROLS_ID} button[data-action="close"]:hover { background: #c42b1c; color: #fff; }
#${CONTROLS_ID} button[data-action="close"]:active { background: #b3261a; color: #fff; }
`;

const GLYPHS = {
  minimize: "",
  maximize: "",
  restore: "",
  close: "",
} as const;

const INTERACTIVE =
  "button, a, input, textarea, select, [contenteditable=''], [contenteditable='true']";

const supportsAppRegion =
  typeof CSS !== "undefined" &&
  (CSS.supports("-webkit-app-region", "drag") || CSS.supports("app-region", "drag"));

/** Mirrors how Chromium resolves app regions: the nearest element that declares one wins. */
function isInDragRegion(target: Element): boolean {
  if (target.closest(INTERACTIVE) !== null) return false;
  if (!supportsAppRegion) return target.closest(".drag-region") !== null;
  for (let node: Element | null = target; node !== null; node = node.parentElement) {
    const style = getComputedStyle(node);
    const region =
      style.getPropertyValue("-webkit-app-region") || style.getPropertyValue("app-region");
    if (region === "no-drag") return false;
    if (region === "drag") return true;
  }
  return false;
}

export function installWindowChrome(host: WindowChromeHost): void {
  let maximized = false;
  let fullscreen = false;
  const geometry = new EventTarget();

  const overlay = {
    get visible() {
      return !fullscreen;
    },
    getTitlebarAreaRect: () =>
      new DOMRect(
        0,
        0,
        Math.max(0, window.innerWidth - CONTROLS_WIDTH),
        fullscreen ? 0 : TITLEBAR_HEIGHT,
      ),
    addEventListener: (type: string, listener: EventListener) =>
      geometry.addEventListener(type, listener),
    removeEventListener: (type: string, listener: EventListener) =>
      geometry.removeEventListener(type, listener),
  };
  Object.defineProperty(navigator, "windowControlsOverlay", {
    configurable: true,
    get: () => overlay,
  });

  const style = document.createElement("style");
  style.textContent = STYLE;

  const controls = document.createElement("div");
  controls.id = CONTROLS_ID;
  controls.setAttribute("role", "toolbar");
  controls.setAttribute("aria-label", "Window");
  const button = (action: WindowAction, label: string, glyph: string) => {
    const element = document.createElement("button");
    element.type = "button";
    element.dataset.action = action;
    element.title = label;
    element.setAttribute("aria-label", label);
    element.tabIndex = -1;
    element.textContent = glyph;
    element.addEventListener("click", () => void host.control(action));
    controls.append(element);
    return element;
  };
  button("minimize", "Minimize", GLYPHS.minimize);
  const maximizeButton = button("toggle-maximize", "Maximize", GLYPHS.maximize);
  button("close", "Close", GLYPHS.close);

  const render = () => {
    controls.hidden = fullscreen;
    maximizeButton.textContent = maximized ? GLYPHS.restore : GLYPHS.maximize;
    maximizeButton.title = maximized ? "Restore" : "Maximize";
    maximizeButton.setAttribute("aria-label", maximizeButton.title);
  };

  const refresh = () => {
    void host
      .readState()
      .then((state) => {
        const changed = state.fullscreen !== fullscreen;
        maximized = state.maximized;
        fullscreen = state.fullscreen;
        render();
        if (changed) geometry.dispatchEvent(new Event("geometrychange"));
      })
      .catch(() => undefined);
  };

  // This runs when the document is created, before it has an <html> or <body> element.
  const observer = new MutationObserver(() => mount());
  const mount = () => {
    const root = document.documentElement;
    if (root === null) return;
    if (!style.isConnected) root.append(style);
    if (document.body !== null && !controls.isConnected) document.body.append(controls);
    if (style.isConnected && controls.isConnected) observer.disconnect();
  };
  observer.observe(document, { childList: true, subtree: true });
  mount();

  window.addEventListener("resize", () => geometry.dispatchEvent(new Event("geometrychange")));
  host.onResize(refresh);
  refresh();

  document.addEventListener("mousedown", (event) => {
    if (event.button !== 0 || !(event.target instanceof Element)) return;
    if (controls.contains(event.target) || !isInDragRegion(event.target)) return;
    if (event.detail === 2) {
      void host.control("toggle-maximize");
    } else {
      void host.control("start-drag");
    }
  });
}
