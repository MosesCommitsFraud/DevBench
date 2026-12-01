import { expect } from "e2e";

import { test, WEB } from "./bench.ts";

test("An invalid host filter keeps the Issues page open", WEB, async ({ bench, app, browser }) => {
  await bench.project("demo");
  await bench.open("/issues?host=true");

  await app.screenshot("issues-invalid-host");
  await expect(browser.locator("h1")).toHaveText("Issues");
});
