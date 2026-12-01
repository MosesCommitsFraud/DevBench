import {
  DesktopSshPromptWindow,
  type SshPromptWindow,
} from "@devbench/desktop-core/DesktopSshPasswordPrompts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";

import * as ElectronWindow from "../electron/ElectronWindow.ts";
import {
  SSH_PASSWORD_PROMPT_CHANNEL,
  SSH_PASSWORD_PROMPT_SETTLED_CHANNEL,
} from "../ipc/channels.ts";

const toPromptWindow = (window: Electron.BrowserWindow): SshPromptWindow => ({
  isDestroyed: () => window.isDestroyed(),
  isMinimized: () => window.isMinimized(),
  restore: () => window.restore(),
  focus: () => window.focus(),
  once: (event, listener) => {
    window.once(event, listener);
  },
  removeListener: (event, listener) => {
    window.removeListener(event, listener);
  },
  sendPrompt: (request) => window.webContents.send(SSH_PASSWORD_PROMPT_CHANNEL, request),
  sendSettled: (requestId) =>
    window.webContents.send(SSH_PASSWORD_PROMPT_SETTLED_CHANNEL, requestId),
});

/** SSH password prompts go to the main window's renderer. */
export const layer = Layer.effect(
  DesktopSshPromptWindow,
  Effect.gen(function* () {
    const windows = yield* ElectronWindow.ElectronWindow;
    return { main: windows.main.pipe(Effect.map(Option.map(toPromptWindow))) };
  }),
);
