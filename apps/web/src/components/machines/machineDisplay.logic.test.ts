import { describe, expect, it } from "vite-plus/test";

import {
  coalescePointerMoves,
  displayDriver,
  rfbButtons,
  screenPoint,
  wheelEvents,
} from "./machineDisplay.logic";

describe("machine display input", () => {
  it("maps DOM buttons to RFB's, where right and middle swap places", () => {
    expect(rfbButtons(0)).toBe(0);
    expect(rfbButtons(1)).toBe(1);
    expect(rfbButtons(2)).toBe(4);
    expect(rfbButtons(4)).toBe(2);
    expect(rfbButtons(3)).toBe(5);
  });

  it("maps a point of the drawn frame to the screen and keeps it on the screen", () => {
    const screen = { width: 1920, height: 1080 };
    expect(screenPoint({ x: 480, y: 270 }, { width: 960, height: 540 }, screen)).toEqual({
      x: 960,
      y: 540,
    });
    expect(screenPoint({ x: -5, y: 9999 }, { width: 960, height: 540 }, screen)).toEqual({
      x: 0,
      y: 1079,
    });
  });

  it("turns a wheel turn into presses of the wheel buttons", () => {
    expect(wheelEvents({ x: 1, y: 2 }, 0, { x: 0, y: 120 })).toEqual([
      { type: "pointer", x: 1, y: 2, buttons: 16 },
      { type: "pointer", x: 1, y: 2, buttons: 0 },
    ]);
    expect(
      wheelEvents({ x: 1, y: 2 }, 1, { x: -3, y: -1 }).map(
        (event) => event.type === "pointer" && event.buttons,
      ),
    ).toEqual([9, 1, 33, 1]);
  });

  it("keeps only the last of several moves with the same buttons", () => {
    expect(
      coalescePointerMoves([
        { type: "pointer", x: 1, y: 1, buttons: 0 },
        { type: "pointer", x: 2, y: 2, buttons: 0 },
        { type: "pointer", x: 2, y: 2, buttons: 1 },
        { type: "key", key: "a", down: true },
        { type: "pointer", x: 3, y: 3, buttons: 1 },
      ]),
    ).toEqual([
      { type: "pointer", x: 2, y: 2, buttons: 0 },
      { type: "pointer", x: 2, y: 2, buttons: 1 },
      { type: "key", key: "a", down: true },
      { type: "pointer", x: 3, y: 3, buttons: 1 },
    ]);
  });

  it("tells this viewer whether it, another viewer or an agent drives the screen", () => {
    expect(displayDriver(null, "a")).toBe("none");
    expect(displayDriver({ kind: "none" }, "a")).toBe("none");
    expect(displayDriver({ kind: "agent", threadId: "t" }, "a")).toBe("agent");
    expect(displayDriver({ kind: "user", viewerId: "a" }, "a")).toBe("you");
    expect(displayDriver({ kind: "user", viewerId: "b" }, "a")).toBe("other-viewer");
  });
});
