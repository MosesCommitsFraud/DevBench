import { describe, expect, it } from "vite-plus/test";

import { resourceTone, usedPercent } from "./machineResources.logic";

describe("machine resources", () => {
  it("tells how much is used, and nothing when a figure is missing", () => {
    expect(usedPercent(200, 50)).toBe(75);
    expect(usedPercent(100, 120)).toBe(0);
    expect(usedPercent(100, undefined)).toBeNull();
    expect(usedPercent(0, 0)).toBeNull();
  });

  it("warns as memory or disk runs out", () => {
    expect([50, 85, 95].map(resourceTone)).toEqual(["normal", "warning", "error"]);
  });
});
