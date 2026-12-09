import { describe, expect, it } from "vite-plus/test";

import {
  collectWrappedTerminalLinkLine,
  extractTerminalLinks,
  isTerminalUrl,
  resolveTerminalLinkTarget,
  type TerminalBufferLineLike,
} from "./terminal-links";

function createBufferLine(text: string, isWrapped = false): TerminalBufferLineLike {
  return {
    isWrapped,
    translateToString: (trimRight = false) => (trimRight ? text.replace(/\s+$/u, "") : text),
  };
}

describe("extractTerminalLinks", () => {
  it.each([String.raw`src\index.ts:12`, String.raw`C:\Users\Jane\project\index.ts:12`])(
    "finds Windows path %s",
    (text) => {
      const line = `error at ${text}: failed`;
      expect(extractTerminalLinks(line)).toEqual([
        { kind: "path", text, start: 9, end: 9 + text.length },
      ]);
    },
  );

  it.each(['"'])("finds paths containing spaces enclosed in %s", (quote) => {
    const text = String.raw`C:\Users\Jane Doe\project\index.ts:12:7`;
    expect(extractTerminalLinks(`see ${quote}${text}${quote}.`)).toEqual([
      { kind: "path", text, start: 5, end: 5 + text.length },
    ]);
    const atText = "src/my contact@support.vue:12:3";
    expect(extractTerminalLinks(`see ${quote}${atText}${quote}.`)).toEqual([
      { kind: "path", text: atText, start: 5, end: 5 + atText.length },
    ]);
  });

  it.each([
    "see README.md, Node.js v22 on 127.0.0.1:3000",
    "run.sh: line 3",
    "my run.sh: line 3: foo: command not found",
  ])("does not treat prose or unsupported locations as a path: %s", (line) => {
    expect(extractTerminalLinks(line)).toEqual([]);
  });

  it("keeps quoted paths and URLs separate without duplicate partial paths", () => {
    const path = String.raw`C:\Jane Doe\index.ts:12`;
    const url = "https://example.com/docs";
    const line = `"${path}" ${url} src/index.ts`;
    expect(extractTerminalLinks(line)).toEqual([
      { kind: "path", text: path, start: 1, end: 1 + path.length },
      { kind: "url", text: url, start: path.length + 3, end: path.length + 3 + url.length },
      { kind: "path", text: "src/index.ts", start: line.length - 12, end: line.length },
    ]);
  });

  it("trims trailing punctuation from links", () => {
    const line = "(https://example.com/docs), ./src/main.ts:12.";
    expect(extractTerminalLinks(line)).toEqual([
      {
        kind: "url",
        text: "https://example.com/docs",
        start: 1,
        end: 25,
      },
      {
        kind: "path",
        text: "./src/main.ts:12",
        start: 28,
        end: 44,
      },
    ]);
  });

  it.each([
    ["https://example.com/wiki/Dune_(2021)", "https://example.com/wiki/Dune_(2021)"],
    ["https://example.com/docs。", "https://example.com/docs"],
    ["/tmp/a.txt:12，然后", "/tmp/a.txt:12"],
    ["https://example.com/文档。", "https://example.com/文档。"],
  ])("trims only unbalanced closing delimiters from %s", (raw, text) => {
    expect(extractTerminalLinks(`see ${raw}`)).toEqual([
      { kind: isTerminalUrl(text) ? "url" : "path", text, start: 4, end: 4 + text.length },
    ]);
  });

  it("finds separate URLs in a Markdown label and destination", () => {
    const label = "https://example.com/?q[0]=1";
    const destination = "https://example.com/wiki/Foo_(bar)";
    const line = `[see ${label}](${destination})`;
    const destinationStart = 7 + label.length;
    expect(extractTerminalLinks(line)).toEqual([
      { kind: "url", text: label, start: 5, end: 5 + label.length },
      { kind: "url", text: destination, start: destinationStart, end: line.length - 1 },
    ]);
  });

  it.each([
    ["    at main (", "file:///tmp/esm/boom.mjs:2:9", ")", "file:///tmp/esm/boom.mjs#L2C9"],
    ["    at main (", "file:///tmp/esm/boom.mjs#v1:2:9", ")", "file:///tmp/esm/boom.mjs#L2C9"],
    ["**", "file:///tmp/esm/boom.mjs:2:9", "**", "file:///tmp/esm/boom.mjs#L2C9"],
    [
      "    at main (",
      "file:///c%3A/my%20app/boom.mjs:10:15",
      ")",
      "file:///c:/my%20app/boom.mjs#L10C15",
    ],
  ])("opens the Node ESM stack frame %s%s%s at its location", (prefix, frame, suffix, target) => {
    const links = extractTerminalLinks(`${prefix}${frame}${suffix}`);
    expect(links).toEqual([
      { kind: "path", text: target, start: prefix.length, end: prefix.length + frame.length },
    ]);
    expect(resolveTerminalLinkTarget(links[0]?.text ?? "", "/repo")).toBe(target);
  });

  it.each([
    "src/app/[id]/page.tsx:3:10",
    "node_modules/.pnpm/react@18.3.1/node_modules/react/index.js:12:5",
    "main.c:1:25",
  ])("keeps the complete relative path %s", (text) => {
    expect(extractTerminalLinks(`see ${text} for details`)).toEqual([
      { kind: "path", text, start: 4, end: 4 + text.length },
    ]);
  });

  it.each([["./src/a.js:1:function inner() {", "./src/a.js:1:function", "./src/a.js:1"]])(
    "keeps %s whole and offers its location as the fallback",
    (line, text, fallback) => {
      expect(extractTerminalLinks(line)).toEqual([
        {
          kind: "path",
          text,
          start: 0,
          end: text.length,
          fallback: { text: fallback, end: fallback.length },
        },
      ]);
    },
  );

  it.each([
    ['  File "/home/dev/app/x.py", line 12, in f', "/home/dev/app/x.py"],
    [String.raw`  File "C:\app\x.py", line 12, in <module>`, String.raw`C:\app\x.py`],
    ["Build file '/home/dev/app/build.gradle' line: 12", "/home/dev/app/build.gradle"],
  ])("opens the quoted path at the line that follows it in %s", (line, path) => {
    const start = line.indexOf(path);
    expect(extractTerminalLinks(line)).toEqual([
      { kind: "path", text: `${path}:12`, start, end: start + path.length },
    ]);
  });

  it.each([
    ["/home/dev/app/run.sh: line 3: foo: command not found", "/home/dev/app/run.sh"],
    ["run.sh: line 3: foo: command not found", "run.sh"],
    ["PHP Warning:  x in /home/dev/app/index.php on line 12", "/home/dev/app/index.php"],
    ['syntax error at /home/dev/app/job.pl line 7, near "}"', "/home/dev/app/job.pl"],
  ])("opens the path at the line the words after it name in %s", (line, path) => {
    const start = line.indexOf(path);
    const row = /line (\d+)/.exec(line)?.[1];
    expect(extractTerminalLinks(line)).toEqual([
      { kind: "path", text: `${path}:${row}`, start, end: start + path.length },
    ]);
  });

  it("keeps the position a quoted traceback path already carries", () => {
    expect(extractTerminalLinks('  File "/home/dev/app/x.py:5", line 12')).toEqual([
      { kind: "path", text: "/home/dev/app/x.py:5", start: 8, end: 28 },
    ]);
  });

  it("finds Windows absolute paths with forward slashes", () => {
    const line = "see C:/Users/someone/project/src/file.ts:42 for details";
    const path = "C:/Users/someone/project/src/file.ts:42";
    const start = line.indexOf(path);
    expect(extractTerminalLinks(line)).toEqual([
      {
        kind: "path",
        text: path,
        start,
        end: start + path.length,
      },
    ]);
  });

  it.each([
    ["**https://example.com/docs**", "https://example.com/docs", 2],
    ["see **https://example.com/docs**.", "https://example.com/docs", 6],
    ["https://example.com/search?q=*", "https://example.com/search?q=*", 0],
    ["**https://example.com/files/***", "https://example.com/files/*", 2],
    ["(**https://example.com/docs**)", "https://example.com/docs", 3],
    ["**https://example.com/search?q=**)**", "https://example.com/search?q=**", 2],
    ["**(https://example.com/docs)**", "https://example.com/docs", 3],
    ["**[https://example.com/docs]**.", "https://example.com/docs", 3],
    ["**see (https://example.com/docs)**", "https://example.com/docs", 7],
    ["**see https://example.com**", "https://example.com", 6],
    ["**see https://example.com.**", "https://example.com", 6],
    ["(**see https://example.com**)", "https://example.com", 7],
    ["*see `https://example.com/?q=*`*", "https://example.com/?q=*", 6],
    ["a ` stray **see (https://example.com)**", "https://example.com", 17],
    ["https://example.com/search?q=)*", "https://example.com/search?q=)*", 0],
    ["**see** (https://example.com/q=)*", "https://example.com/q=)*", 9],
    ["**see**: https://example.com/search?q=)**", "https://example.com/search?q=)**", 9],
    ["`**`: https://example.com/search?q=)**", "https://example.com/search?q=)**", 6],
    ["2*3 https://example.com/search?q=)*", "https://example.com/search?q=)*", 4],
    ["a*b (https://example.com/q=)*", "https://example.com/q=)*", 5],
  ])(
    "ends a URL before the Markdown emphasis marks around it, and only those, in %s",
    (line, text, start) => {
      expect(extractTerminalLinks(line)).toEqual([
        { kind: "url", text, start, end: start + text.length },
      ]);
    },
  );

  it.each([
    ["see **/etc/hosts** now", "/etc/hosts", 6],
    ["(**./src/main.ts:12:3**)", "./src/main.ts:12:3", 3],
    ["**~/notes/todo.md**.", "~/notes/todo.md", 2],
    ["**see ./src/app.ts**", "./src/app.ts", 6],
    ["**(see ./src/app.ts)**", "./src/app.ts", 7],
    ["(**see ./src/app.ts**)", "./src/app.ts", 7],
  ])("ends a path before the Markdown emphasis marks around it in %s", (line, text, start) => {
    expect(extractTerminalLinks(line)).toEqual([
      { kind: "path", text, start, end: start + text.length },
    ]);
  });

  it.each([["./main.go:10:5: undefined: x", "./main.go:10:5"]])(
    "drops the colon that ends a compiler diagnostic location in %s",
    (line, text) => {
      const start = line.indexOf(text);
      expect(extractTerminalLinks(line)).toEqual([
        { kind: "path", text, start, end: start + text.length },
      ]);
    },
  );

  it.each([
    ['grep -n "TODO" src/app.ts | grep -v "done"', ["src/app.ts"]],
    ["don't edit src/app.ts — it's generated", ["src/app.ts"]],
    [String.raw`{"msg":"Failed to load \"src/my app.ts:12:4\" from disk"}`, ["src/my app.ts:12:4"]],
    [
      String.raw`copy "..\my dir\" "\\server\my share\" "My Folder\child\"`,
      ["..\\my dir\\", "\\\\server\\my share\\", "My Folder\\child\\"],
    ],
    [`{"msg":"ENOENT: no such file, open '/tmp/my file.txt'"}`, ["/tmp/my file.txt"]],
    [`echo "it's 'src/my file.ts'"`, ["src/my file.ts"]],
    ["print(b'my dir/a.txt')", ["my dir/a.txt"]],
    ["'Program Files/x.txt's", ["Program Files/x.txt"]],
    [`echo '"' "/my folder/app.ts"`, ["/my folder/app.ts"]],
    [`end of a wrapped string" then "src/my file.ts"`, ["src/my file.ts"]],
  ])("pairs only the quotes that enclose a path in %s", (line, texts) => {
    expect(extractTerminalLinks(line).map((match) => match.text)).toEqual(texts);
  });
});

describe("collectWrappedTerminalLinkLine", () => {
  it("reconstructs a wrapped line from any physical row", () => {
    const firstSegment = "see https://example.com/a";
    const secondSegment = "/bc?x=1";
    const lines = [
      createBufferLine("prompt> "),
      createBufferLine(firstSegment),
      createBufferLine(secondSegment, true),
      createBufferLine("done"),
    ];

    const fromFirstRow = collectWrappedTerminalLinkLine(2, (index) => lines[index]);
    const fromWrappedRow = collectWrappedTerminalLinkLine(3, (index) => lines[index]);

    expect(fromFirstRow).toEqual({
      text: `${firstSegment}${secondSegment}`,
      segments: [
        {
          bufferLineNumber: 2,
          text: firstSegment,
          startIndex: 0,
          endIndex: firstSegment.length,
        },
        {
          bufferLineNumber: 3,
          text: secondSegment,
          startIndex: firstSegment.length,
          endIndex: firstSegment.length + secondSegment.length,
        },
      ],
    });
    expect(fromWrappedRow).toEqual(fromFirstRow);
  });
});

describe("resolvePathLinkTarget", () => {
  it.each([["src/main.ts", "/repo/src/main.ts"]])(
    "preserves a TypeScript compiler location on %s",
    (path, target) => {
      const text = `${path}(42,7)`;
      const links = extractTerminalLinks(`${text}: error TS2322: Type mismatch`);
      expect(links).toEqual([{ kind: "path", text: `${path}:42:7`, start: 0, end: text.length }]);
      expect(resolveTerminalLinkTarget(links[0]?.text ?? "", "/repo")).toBe(`${target}:42:7`);
    },
  );
});
