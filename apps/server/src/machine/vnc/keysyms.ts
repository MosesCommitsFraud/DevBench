/** X11 keysyms, which RFB key events carry, for the keys agents and the viewer press. */

const XK = {
  BackSpace: 0xff08,
  Tab: 0xff09,
  Return: 0xff0d,
  Pause: 0xff13,
  ScrollLock: 0xff14,
  Escape: 0xff1b,
  Delete: 0xffff,
  Home: 0xff50,
  Left: 0xff51,
  Up: 0xff52,
  Right: 0xff53,
  Down: 0xff54,
  PageUp: 0xff55,
  PageDown: 0xff56,
  End: 0xff57,
  Print: 0xff61,
  Insert: 0xff63,
  Menu: 0xff67,
  NumLock: 0xff7f,
  F1: 0xffbe,
  ShiftLeft: 0xffe1,
  ShiftRight: 0xffe2,
  ControlLeft: 0xffe3,
  ControlRight: 0xffe4,
  CapsLock: 0xffe5,
  AltLeft: 0xffe9,
  AltRight: 0xffea,
  SuperLeft: 0xffeb,
  SuperRight: 0xffec,
  Space: 0x0020,
} as const;

/** Lower-case names agents write in combos, and DOM `KeyboardEvent.key` names the viewer sends. */
const NAMED: ReadonlyMap<string, number> = new Map([
  ["enter", XK.Return],
  ["return", XK.Return],
  ["tab", XK.Tab],
  ["escape", XK.Escape],
  ["esc", XK.Escape],
  ["backspace", XK.BackSpace],
  ["delete", XK.Delete],
  ["del", XK.Delete],
  ["insert", XK.Insert],
  ["ins", XK.Insert],
  ["home", XK.Home],
  ["end", XK.End],
  ["pageup", XK.PageUp],
  ["pgup", XK.PageUp],
  ["pagedown", XK.PageDown],
  ["pgdn", XK.PageDown],
  ["left", XK.Left],
  ["arrowleft", XK.Left],
  ["right", XK.Right],
  ["arrowright", XK.Right],
  ["up", XK.Up],
  ["arrowup", XK.Up],
  ["down", XK.Down],
  ["arrowdown", XK.Down],
  ["space", XK.Space],
  ["spacebar", XK.Space],
  ["printscreen", XK.Print],
  ["print", XK.Print],
  ["prtsc", XK.Print],
  ["pause", XK.Pause],
  ["scrolllock", XK.ScrollLock],
  ["numlock", XK.NumLock],
  ["capslock", XK.CapsLock],
  ["menu", XK.Menu],
  ["contextmenu", XK.Menu],
  ["apps", XK.Menu],
  ["shift", XK.ShiftLeft],
  ["ctrl", XK.ControlLeft],
  ["control", XK.ControlLeft],
  ["alt", XK.AltLeft],
  ["option", XK.AltLeft],
  ["altgraph", XK.AltRight],
  ["win", XK.SuperLeft],
  ["windows", XK.SuperLeft],
  ["super", XK.SuperLeft],
  ["meta", XK.SuperLeft],
  ["cmd", XK.SuperLeft],
  ["os", XK.SuperLeft],
  ...Array.from({ length: 12 }, (_, index) => [`f${index + 1}`, XK.F1 + index] as const),
]);

const MODIFIERS: ReadonlySet<number> = new Set([
  XK.ShiftLeft,
  XK.ShiftRight,
  XK.ControlLeft,
  XK.ControlRight,
  XK.AltLeft,
  XK.AltRight,
  XK.SuperLeft,
  XK.SuperRight,
]);

export const SHIFT_KEYSYM = XK.ShiftLeft;

/**
 * The keysym of one character. Latin-1 keysyms equal their code points; other Unicode
 * characters use X11's 0x01000000 + code point.
 */
export function characterKeysym(character: string): number | null {
  const codePoint = character.codePointAt(0);
  if (codePoint === undefined || [...character].length !== 1) return null;
  if (character === "\n" || character === "\r") return XK.Return;
  if (character === "\t") return XK.Tab;
  if (codePoint < 0x20 || (codePoint >= 0x7f && codePoint < 0xa0)) return null;
  return codePoint <= 0xff ? codePoint : 0x01000000 + codePoint;
}

/** A key name such as `enter`, `F5`, `ArrowUp` or `win`, or a single character. */
export function keyKeysym(key: string): number | null {
  const named = NAMED.get(key.toLowerCase());
  if (named !== undefined) return named;
  return characterKeysym(key);
}

const isModifierKeysym = (keysym: number) => MODIFIERS.has(keysym);

export interface KeyCombo {
  readonly modifiers: ReadonlyArray<number>;
  readonly key: number;
}

/**
 * `ctrl+alt+delete`, `win+r`, `shift+tab` or a single key. A combo of modifiers only, such as
 * `win`, presses the last one as the key. Letters are sent lower case, as a keyboard sends them
 * under modifiers; `shift+a` is how to get `A`.
 */
export function parseKeyCombo(text: string): KeyCombo | string {
  // `ctrl++` means ctrl and plus.
  const parts = text
    .trim()
    .replace(/\+\+$/, "+plus")
    .split("+")
    .map((part) => part.trim());
  if (parts.some((part) => part === "")) return `"${text}" is not a key combo such as ctrl+c.`;
  const keysyms: Array<number> = [];
  for (const part of parts) {
    const keysym =
      part.toLowerCase() === "plus"
        ? 0x2b
        : keyKeysym(part.length === 1 ? part.toLowerCase() : part);
    if (keysym === null) return `Unknown key "${part}".`;
    keysyms.push(keysym);
  }
  const key = keysyms.pop()!;
  if (keysyms.some((keysym) => !isModifierKeysym(keysym))) {
    return `Only modifiers (ctrl, alt, shift, win) can come before the last key in "${text}".`;
  }
  return { modifiers: keysyms, key };
}

// What a US layout needs Shift for. Servers that map keysyms to scan codes (QEMU among them)
// type the unshifted key unless Shift is down, so typing holds it for these.
const SHIFTED = new Set('~!@#$%^&*()_+{}|:"<>?ABCDEFGHIJKLMNOPQRSTUVWXYZ');

export interface TypedKey {
  readonly keysym: number;
  readonly shift: boolean;
}

/** Key presses that type `text`, each character as its own keysym; a newline presses Enter. */
export function textKeys(text: string): ReadonlyArray<TypedKey> {
  const keys: Array<TypedKey> = [];
  for (const character of text.replaceAll("\r\n", "\n")) {
    const keysym = characterKeysym(character);
    if (keysym !== null) keys.push({ keysym, shift: SHIFTED.has(character) });
  }
  return keys;
}
