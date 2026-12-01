import { describe, expect, it } from "@effect/vitest";

import { expectedCapture, type InputStep, planActions, scaleFor } from "./inputPlan.ts";

const HALF = { image: { width: 960, height: 540 }, screen: { width: 1920, height: 1080 } };

const pointers = (steps: ReadonlyArray<InputStep> | string) =>
  typeof steps === "string" ? steps : steps.filter((step) => step.type === "pointer");
const keys = (steps: ReadonlyArray<InputStep> | string) =>
  typeof steps === "string"
    ? steps
    : steps.flatMap((step) => (step.type === "key" ? [[step.keysym, step.down] as const] : []));

describe("coordinate scaling", () => {
  it("expects the size a capture is scaled to, and uses the last capture of the same screen", () => {
    expect(expectedCapture({ width: 3200, height: 1800 }, 1600).image).toEqual({
      width: 1600,
      height: 900,
    });
    expect(expectedCapture({ width: 1280, height: 800 }, 1600).image).toEqual({
      width: 1280,
      height: 800,
    });
    expect(scaleFor(HALF, { width: 1920, height: 1080 }, 1600)).toBe(HALF);
    // The screen changed size since that capture: its pixels no longer map.
    expect(scaleFor(HALF, { width: 1024, height: 768 }, 1600).image).toEqual({
      width: 1024,
      height: 768,
    });
  });

  it("scales screenshot pixels to the screen and keeps them on it", () => {
    expect(pointers(planActions([{ type: "move", x: 480, y: 270 }], HALF))).toEqual([
      { type: "pointer", x: 960, y: 540, buttons: 0 },
    ]);
    expect(pointers(planActions([{ type: "move", x: 5000, y: 9000 }], HALF))).toEqual([
      { type: "pointer", x: 1919, y: 1079, buttons: 0 },
    ]);
  });
});

describe("planActions", () => {
  it("clicks with a press and a release, twice for a double click", () => {
    expect(pointers(planActions([{ type: "click", x: 10, y: 20, button: "right" }], HALF))).toEqual(
      [
        { type: "pointer", x: 20, y: 40, buttons: 0 },
        { type: "pointer", x: 20, y: 40, buttons: 4 },
        { type: "pointer", x: 20, y: 40, buttons: 0 },
      ],
    );
    const double = pointers(planActions([{ type: "click", x: 10, y: 20, double: true }], HALF));
    expect(typeof double !== "string" && double.map((step) => step.buttons)).toEqual([
      0, 1, 0, 1, 0,
    ]);
  });

  it("drags through intermediate points with the button held", () => {
    const steps = pointers(
      planActions([{ type: "drag", from: { x: 0, y: 0 }, to: { x: 50, y: 0 } }], HALF),
    );
    if (typeof steps === "string") throw new Error(steps);
    expect(steps[0]).toEqual({ type: "pointer", x: 0, y: 0, buttons: 0 });
    expect(steps[1]).toEqual({ type: "pointer", x: 0, y: 0, buttons: 1 });
    expect(steps.at(-2)).toEqual({ type: "pointer", x: 100, y: 0, buttons: 1 });
    expect(steps.at(-1)).toEqual({ type: "pointer", x: 100, y: 0, buttons: 0 });
    expect(steps.length).toBe(13);
  });

  it("scrolls with wheel buttons, down and right for positive steps", () => {
    const steps = pointers(planActions([{ type: "scroll", x: 1, y: 1, dy: 2, dx: -1 }], HALF));
    expect(typeof steps !== "string" && steps.map((step) => step.buttons)).toEqual([
      0, 16, 0, 16, 0, 32, 0,
    ]);
  });

  it("types text and presses combos with modifiers around the key", () => {
    expect(keys(planActions([{ type: "type", text: "aB" }], HALF))).toEqual([
      [0x61, true],
      [0x61, false],
      [0xffe1, true],
      [0x42, true],
      [0x42, false],
      [0xffe1, false],
    ]);
    expect(keys(planActions([{ type: "key", keys: "ctrl+alt+delete" }], HALF))).toEqual([
      [0xffe3, true],
      [0xffe9, true],
      [0xffff, true],
      [0xffff, false],
      [0xffe9, false],
      [0xffe3, false],
    ]);
  });

  it("waits, and refuses a combo it cannot press", () => {
    expect(planActions([{ type: "wait", ms: 500 }], HALF)).toEqual([{ type: "wait", ms: 500 }]);
    expect(planActions([{ type: "key", keys: "ctrl+nope" }], HALF)).toBe('Unknown key "nope".');
  });
});
