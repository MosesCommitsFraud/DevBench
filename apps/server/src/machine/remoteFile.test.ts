import { describe, expect, it } from "@effect/vitest";

import { editText, textLines } from "./remoteFile.ts";

describe("remote files", () => {
  it("returns the lines asked for and says when there are more", () => {
    const text = "a\r\nb\r\nc\r\n";
    expect(textLines(text, {}, 100)).toEqual({
      text: "a\nb\nc",
      firstLine: 1,
      totalLines: 3,
      truncated: false,
    });
    expect(textLines(text, { offset: 2, limit: 1 }, 100)).toMatchObject({
      text: "b",
      firstLine: 2,
      truncated: true,
    });
    expect(textLines("abcdef", {}, 3)).toMatchObject({ text: "abc", truncated: true });
  });

  it("edits in order, keeping Windows line ends and the byte order mark", () => {
    expect(
      editText("\uFEFFone\r\ntwo\r\n", [
        { oldText: "one\ntwo", newText: "1\n2" },
        { oldText: "2", newText: "$&" },
      ]),
    ).toEqual({ ok: true, text: "\uFEFF1\r\n$&\r\n" });
  });

  it("refuses a text that is missing, repeated or empty", () => {
    for (const oldText of ["x", "a", ""]) {
      expect(editText("aa", [{ oldText, newText: "b" }]).ok).toBe(false);
    }
  });
});
