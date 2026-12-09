import { expect } from "e2e";

import { test, WEB } from "./bench.ts";

test(
  "A long Markdown preview resolves a reference defined after a fence in a list",
  WEB,
  async ({ bench, app, screen }) => {
    const markdown = [
      "[Release notes][release]",
      "",
      "Background for this release. ".repeat(180),
      "",
      "## Appendix",
      "",
      "100. Example",
      "     ```text",
      "     sample",
      "     ```",
      "",
      "     [release]: https://example.com/releases",
      "",
    ].join("\n");
    const project = await bench.project("documentation", { "release.md": markdown });
    const thread = await bench.thread({
      project,
      title: "Release notes",
      messages: ['See :codex-file-citation{path="release.md"}'],
    });
    await bench.open(thread);
    await screen.getByRole("button", /^Agent See/).tap();
    await screen.getByRole("link", /^release\.md/).tap();
    await screen.getByRole("button", "Show rendered markdown").tap();
    await screen.getByText("Background for this release.", { exact: false }).waitFor();
    await app.screenshot("reference-after-closed-fence");
    expect(await screen.getByRole("link", "Release notes").count()).toBe(1);
  },
);
