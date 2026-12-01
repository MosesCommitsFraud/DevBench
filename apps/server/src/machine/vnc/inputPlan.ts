import type { MachineInputAction, MachineMouseButton } from "@devbench/contracts";

import { parseKeyCombo, SHIFT_KEYSYM, textKeys } from "./keysyms.ts";
import {
  BUTTON_LEFT,
  BUTTON_MIDDLE,
  BUTTON_RIGHT,
  WHEEL_DOWN,
  WHEEL_LEFT,
  WHEEL_RIGHT,
  WHEEL_UP,
} from "./rfb.ts";

export type InputStep =
  | { readonly type: "pointer"; readonly x: number; readonly y: number; readonly buttons: number }
  | { readonly type: "key"; readonly keysym: number; readonly down: boolean }
  | { readonly type: "wait"; readonly ms: number };

export interface Size {
  readonly width: number;
  readonly height: number;
}

/** A screenshot's size next to the screen it showed, to map its pixels back to the screen's. */
export interface CaptureScale {
  readonly image: Size;
  readonly screen: Size;
}

/**
 * The size a screenshot of `screen` has after `downscale` to `maxEdge`, so coordinates still map
 * when an agent acts before taking a screenshot of this screen.
 */
export function expectedCapture(screen: Size, maxEdge: number): CaptureScale {
  const scale = Math.max(screen.width, screen.height) / maxEdge;
  if (scale <= 1) return { image: screen, screen };
  return {
    image: {
      width: Math.max(1, Math.round(screen.width / scale)),
      height: Math.max(1, Math.round(screen.height / scale)),
    },
    screen,
  };
}

/** The capture to map coordinates with: the last one if it showed this screen size. */
export function scaleFor(last: CaptureScale | undefined, screen: Size, maxEdge: number) {
  return last !== undefined &&
    last.screen.width === screen.width &&
    last.screen.height === screen.height
    ? last
    : expectedCapture(screen, maxEdge);
}

const BUTTONS: Readonly<Record<MachineMouseButton, number>> = {
  left: BUTTON_LEFT,
  middle: BUTTON_MIDDLE,
  right: BUTTON_RIGHT,
};

// Guests miss presses and releases that arrive in the same instant; a short gap reads as a click.
const CLICK_GAP_MS = 30;
const DRAG_STEPS = 10;

/** The pointer and key events that carry out `actions`, or why one of them cannot be done. */
export function planActions(
  actions: ReadonlyArray<MachineInputAction>,
  scale: CaptureScale,
): ReadonlyArray<InputStep> | string {
  const factorX = scale.screen.width / scale.image.width;
  const factorY = scale.screen.height / scale.image.height;
  const at = (x: number, y: number) => ({
    x: Math.max(0, Math.min(scale.screen.width - 1, Math.round(x * factorX))),
    y: Math.max(0, Math.min(scale.screen.height - 1, Math.round(y * factorY))),
  });
  const steps: Array<InputStep> = [];
  const pointer = (point: { readonly x: number; readonly y: number }, buttons: number) =>
    steps.push({ type: "pointer", ...point, buttons });
  const wait = (ms: number) => steps.push({ type: "wait", ms });
  const press = (keysym: number, down: boolean) => steps.push({ type: "key", keysym, down });

  for (const action of actions) {
    switch (action.type) {
      case "move":
        pointer(at(action.x, action.y), 0);
        break;
      case "click": {
        const point = at(action.x, action.y);
        const button = BUTTONS[action.button ?? "left"];
        pointer(point, 0);
        for (let count = action.double === true ? 2 : 1; count > 0; count--) {
          wait(CLICK_GAP_MS);
          pointer(point, button);
          wait(CLICK_GAP_MS);
          pointer(point, 0);
        }
        break;
      }
      case "drag": {
        const from = at(action.from.x, action.from.y);
        const to = at(action.to.x, action.to.y);
        const button = BUTTONS[action.button ?? "left"];
        pointer(from, 0);
        wait(CLICK_GAP_MS);
        pointer(from, button);
        // Intermediate moves: many apps start a drag only after the pointer moved while pressed.
        for (let step = 1; step <= DRAG_STEPS; step++) {
          wait(15);
          pointer(
            {
              x: Math.round(from.x + ((to.x - from.x) * step) / DRAG_STEPS),
              y: Math.round(from.y + ((to.y - from.y) * step) / DRAG_STEPS),
            },
            button,
          );
        }
        wait(CLICK_GAP_MS);
        pointer(to, 0);
        break;
      }
      case "scroll": {
        const point = at(action.x, action.y);
        pointer(point, 0);
        const wheel = (count: number, positive: number, negative: number) => {
          for (let step = 0; step < Math.abs(count); step++) {
            pointer(point, count > 0 ? positive : negative);
            pointer(point, 0);
          }
        };
        wheel(action.dy ?? 0, WHEEL_DOWN, WHEEL_UP);
        wheel(action.dx ?? 0, WHEEL_RIGHT, WHEEL_LEFT);
        break;
      }
      case "type":
        for (const key of textKeys(action.text)) {
          if (key.shift) press(SHIFT_KEYSYM, true);
          press(key.keysym, true);
          press(key.keysym, false);
          if (key.shift) press(SHIFT_KEYSYM, false);
        }
        break;
      case "key": {
        const combo = parseKeyCombo(action.keys);
        if (typeof combo === "string") return combo;
        for (const modifier of combo.modifiers) press(modifier, true);
        press(combo.key, true);
        wait(CLICK_GAP_MS);
        press(combo.key, false);
        for (const modifier of combo.modifiers.toReversed()) press(modifier, false);
        break;
      }
      case "wait":
        wait(action.ms);
        break;
    }
  }
  return steps;
}
