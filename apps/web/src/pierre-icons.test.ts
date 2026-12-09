import { assert, describe, it } from "vite-plus/test";

import { DEVBENCH_PIERRE_ICONS } from "./pierre-icons";

describe("Pierre file icons", () => {
  it("ships every custom icon referenced by the extended resolver", () => {
    const customIconNames = new Set(
      [
        ...Object.values(DEVBENCH_PIERRE_ICONS.byFileName),
        ...Object.values(DEVBENCH_PIERRE_ICONS.byFileExtension),
      ].filter((name) => name.startsWith("devbench-")),
    );
    for (const iconName of customIconNames) {
      assert.include(DEVBENCH_PIERRE_ICONS.spriteSheet, `id="${iconName}"`);
    }
  });
});
