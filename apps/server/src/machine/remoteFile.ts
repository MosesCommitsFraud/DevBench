import type { MachineFileEdit, MachineReadFileResult } from "@devbench/contracts";

/** The lines asked for, cut to what fits `maxChars`. */
export function textLines(
  text: string,
  range: { readonly offset?: number | undefined; readonly limit?: number | undefined },
  maxChars: number,
): MachineReadFileResult {
  const lines = text.replace(/^\uFEFF/, "").split(/\r?\n/);
  if (lines.at(-1) === "") lines.pop();
  const start = (range.offset ?? 1) - 1;
  const wanted = lines.slice(start, range.limit === undefined ? undefined : start + range.limit);
  const full = wanted.join("\n");
  const shown = full.slice(0, maxChars);
  return {
    text: shown,
    firstLine: start + 1,
    totalLines: lines.length,
    truncated: shown.length < full.length || start + wanted.length < lines.length,
  };
}

/** Replaces each `oldText`, which must occur exactly once, keeping the file's line ends. */
export function editText(
  text: string,
  edits: ReadonlyArray<MachineFileEdit>,
): { readonly ok: true; readonly text: string } | { readonly ok: false; readonly reason: string } {
  const windowsLines = text.includes("\r\n");
  const adapt = (part: string) =>
    windowsLines ? part.replaceAll("\r\n", "\n").replaceAll("\n", "\r\n") : part;
  let result = text;
  for (const [index, edit] of edits.entries()) {
    const oldText = adapt(edit.oldText);
    const at = oldText === "" ? -1 : result.indexOf(oldText);
    const again = at === -1 ? -1 : result.indexOf(oldText, at + 1);
    if (at === -1 || again !== -1) {
      return {
        ok: false,
        reason: `edit ${index + 1}: oldText occurs ${at === -1 ? "nowhere" : "more than once"}. Nothing was written.`,
      };
    }
    result = result.slice(0, at) + adapt(edit.newText) + result.slice(at + oldText.length);
  }
  return { ok: true, text: result };
}
