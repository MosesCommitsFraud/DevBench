import { expect } from "e2e";

import { test, WEB } from "./bench.ts";

test(
  "A seeded thread opens by its link and shows its history",
  WEB,
  async ({ bench, app, screen }) => {
    const project = await bench.project("demo");
    const thread = await bench.thread({
      project,
      title: "Earlier work",
      messages: ["first", "second"],
    });
    await bench.open(thread);

    await expect(screen.getByText("second fixture turn complete", { exact: false })).toBeVisible();
    await app.screenshot("thread");
  },
);
