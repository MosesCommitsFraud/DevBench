// The colours of DevBench's terminals (SSH shells and devbenchd sessions), from the app's theme.
import { theme, token } from "./theme.svelte";

export function terminalTheme() {
  const dark = theme() === "dark";
  return {
    background: token("--sunken"),
    foreground: token("--text"),
    cursor: token("--on"),
    cursorAccent: token("--sunken"),
    selectionBackground: dark ? "rgba(58,108,240,0.35)" : "rgba(36,87,230,0.2)",
    black: dark ? "#1a2238" : "#0f1b3d",
    brightBlack: dark ? "#5b6480" : "#6b7287",
    blue: dark ? "#6b8ff2" : "#2457e6",
    brightBlue: dark ? "#8aa8f7" : "#1d47c0",
    cyan: dark ? "#2dd4bf" : "#0f8f80",
    brightCyan: dark ? "#5eead4" : "#12a594",
    green: dark ? "#7fd1a0" : "#1f8a4c",
    brightGreen: dark ? "#a3e4bc" : "#2a9d5c",
    yellow: dark ? "#e8c26a" : "#9a6a00",
    brightYellow: dark ? "#f0d48f" : "#b88300",
    red: dark ? "#ef7a7e" : "#c2363b",
    brightRed: dark ? "#f59a9d" : "#d94c51",
    magenta: dark ? "#c39af0" : "#7c3fc2",
    brightMagenta: dark ? "#d6b8f5" : "#9256d6",
    white: dark ? "#c8cdd9" : "#475170",
    brightWhite: dark ? "#eceef4" : "#0f1b3d",
  };
}

export const terminalFont = '"JetBrains Mono", "Cascadia Mono", Consolas, monospace';
