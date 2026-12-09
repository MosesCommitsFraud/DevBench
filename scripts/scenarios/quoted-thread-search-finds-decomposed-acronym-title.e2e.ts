import { expect } from "e2e";

import { test, WEB } from "./bench.ts";

test(
  "Quoted thread search finds an acronym before an accented title word",
  WEB,
  async ({ bench, app, screen }) => {
    const project = await bench.project("demo");
    const composed = "Open APIÉditeur";
    const decomposed = "Open APIE\u0301diteur";
    const shouted = "Open APIE\u0301DITEUR";
    await bench.thread({ project, title: shouted, messages: ["Start"] });
    await bench.thread({ project, title: decomposed, messages: ["Start"] });
    const thread = await bench.thread({ project, title: composed, messages: ["Start"] });
    await bench.open(thread);

    await screen.getByRole("combobox", "Search threads").fill('"open api"');
    const results = screen.getByRole("listbox", "Thread search results");
    await results.getByText(composed, { exact: true }).waitFor();
    await app.screenshot("quoted-acronym-title-results");
    await expect(results.getByText(decomposed, { exact: true })).toBeVisible();
    await expect(results.getByText(shouted, { exact: true })).toBeHidden();
  },
);
