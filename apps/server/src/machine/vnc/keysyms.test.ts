import { describe, expect, it } from "@effect/vitest";

import { characterKeysym, keyKeysym, parseKeyCombo, textKeys } from "./keysyms.ts";

describe("keysyms", () => {
  it("maps key names agents write and DOM key names the viewer sends", () => {
    expect(keyKeysym("enter")).toBe(0xff0d);
    expect(keyKeysym("Enter")).toBe(0xff0d);
    expect(keyKeysym("Tab")).toBe(0xff09);
    expect(keyKeysym("Escape")).toBe(0xff1b);
    expect(keyKeysym("Backspace")).toBe(0xff08);
    expect(keyKeysym("ArrowLeft")).toBe(0xff51);
    expect(keyKeysym("down")).toBe(0xff54);
    expect(keyKeysym("F1")).toBe(0xffbe);
    expect(keyKeysym("f12")).toBe(0xffc9);
    expect(keyKeysym("Control")).toBe(0xffe3);
    expect(keyKeysym("Meta")).toBe(0xffeb);
    expect(keyKeysym("win")).toBe(0xffeb);
    expect(keyKeysym("Delete")).toBe(0xffff);
    expect(keyKeysym(" ")).toBe(0x20);
    expect(keyKeysym("Unidentified")).toBeNull();
  });

  it("maps characters to Latin-1 or Unicode keysyms", () => {
    expect(characterKeysym("a")).toBe(0x61);
    expect(characterKeysym("A")).toBe(0x41);
    expect(characterKeysym("ä")).toBe(0xe4);
    expect(characterKeysym("€")).toBe(0x010020ac);
    expect(characterKeysym("\n")).toBe(0xff0d);
    expect(characterKeysym("\u0001")).toBeNull();
    expect(characterKeysym("ab")).toBeNull();
  });

  it("parses combos into modifiers and a key", () => {
    expect(parseKeyCombo("ctrl+alt+delete")).toEqual({
      modifiers: [0xffe3, 0xffe9],
      key: 0xffff,
    });
    expect(parseKeyCombo("win+r")).toEqual({ modifiers: [0xffeb], key: 0x72 });
    expect(parseKeyCombo("Ctrl+Shift+Esc")).toEqual({ modifiers: [0xffe3, 0xffe1], key: 0xff1b });
    expect(parseKeyCombo("ctrl+C")).toEqual({ modifiers: [0xffe3], key: 0x63 });
    expect(parseKeyCombo("ctrl++")).toEqual({ modifiers: [0xffe3], key: 0x2b });
    expect(parseKeyCombo("win")).toEqual({ modifiers: [], key: 0xffeb });
    expect(parseKeyCombo("alt + f4")).toEqual({ modifiers: [0xffe9], key: 0xffc1 });
  });

  it("explains combos it cannot press", () => {
    expect(parseKeyCombo("ctrl+")).toContain("not a key combo");
    expect(parseKeyCombo("ctrl+bogus")).toContain('Unknown key "bogus"');
    expect(parseKeyCombo("a+b")).toContain("Only modifiers");
  });

  it("types text with Shift for the characters a US layout shifts", () => {
    expect(textKeys("Hi!\r\n")).toEqual([
      { keysym: 0x48, shift: true },
      { keysym: 0x69, shift: false },
      { keysym: 0x21, shift: true },
      { keysym: 0xff0d, shift: false },
    ]);
  });
});
