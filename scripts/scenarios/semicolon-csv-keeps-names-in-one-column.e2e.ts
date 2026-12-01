import { expect } from "e2e";

import { test, WEB } from "./bench.ts";

test("Semicolon CSV keeps commas in names", WEB, async ({ bench, app, browser, screen }) => {
  const project = await bench.project("demo", {
    "people.csv": "Last, first;Role\nDoe, Jane;Engineer\nRoe, Rick;Designer\nPrince;Artist\n",
  });
  const thread = await bench.thread({ project, title: "Check people", messages: ["Start"] });
  await bench.open(thread);
  await screen.getByText("fixture turn complete", { exact: false }).waitFor();
  await browser.keyboard.press("Control+p");
  await screen.getByPlaceholder("Search files…").fill("people.csv");
  await screen.getByRole("option", "people.csv", { exact: false }).tap();

  const name = screen.getByText(/^Doe(?:, Jane)?$/);
  await name.waitFor();
  await app.screenshot("people-table");
  await expect(name).toHaveText("Doe, Jane");
});
