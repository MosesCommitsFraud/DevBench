import type { MachineDisplayController, MachineDisplayInputEvent } from "@devbench/contracts";

/** RFB pointer mask bits. DOM `buttons` has right and middle the other way round. */
const RFB_LEFT = 1;
const RFB_MIDDLE = 2;
const RFB_RIGHT = 4;
const RFB_WHEEL_UP = 8;
const RFB_WHEEL_DOWN = 16;
const RFB_WHEEL_LEFT = 32;
const RFB_WHEEL_RIGHT = 64;

/** DOM `MouseEvent.buttons` as an RFB pointer mask. */
export function rfbButtons(domButtons: number): number {
  return (
    (domButtons & 1 ? RFB_LEFT : 0) |
    (domButtons & 2 ? RFB_RIGHT : 0) |
    (domButtons & 4 ? RFB_MIDDLE : 0)
  );
}

export interface ScreenSize {
  readonly width: number;
  readonly height: number;
}

/**
 * The screen pixel under a point of the drawn frame. The frame keeps the screen's aspect ratio,
 * so the point scales by the drawn size alone.
 */
export function screenPoint(
  offset: { readonly x: number; readonly y: number },
  drawn: ScreenSize,
  screen: ScreenSize,
): { readonly x: number; readonly y: number } {
  const clamp = (value: number, size: number) => Math.max(0, Math.min(size - 1, Math.round(value)));
  return {
    x: clamp((offset.x / Math.max(1, drawn.width)) * screen.width, screen.width),
    y: clamp((offset.y / Math.max(1, drawn.height)) * screen.height, screen.height),
  };
}

/** A wheel turn as a press and release of RFB's wheel buttons, one per notch. */
export function wheelEvents(
  point: { readonly x: number; readonly y: number },
  buttons: number,
  delta: { readonly x: number; readonly y: number },
): ReadonlyArray<MachineDisplayInputEvent> {
  const events: Array<MachineDisplayInputEvent> = [];
  const press = (wheel: number) => {
    events.push({ type: "pointer", ...point, buttons: buttons | wheel });
    events.push({ type: "pointer", ...point, buttons });
  };
  if (delta.y !== 0) press(delta.y > 0 ? RFB_WHEEL_DOWN : RFB_WHEEL_UP);
  if (delta.x !== 0) press(delta.x > 0 ? RFB_WHEEL_RIGHT : RFB_WHEEL_LEFT);
  return events;
}

/** Ctrl+Alt+Delete, which the browser cannot pass on from the keyboard. */
export const CTRL_ALT_DELETE: ReadonlyArray<MachineDisplayInputEvent> = [
  { type: "key", key: "Control", down: true },
  { type: "key", key: "Alt", down: true },
  { type: "key", key: "Delete", down: true },
  { type: "key", key: "Delete", down: false },
  { type: "key", key: "Alt", down: false },
  { type: "key", key: "Control", down: false },
];

export type DisplayDriver = "you" | "other-viewer" | "agent" | "none";

/** Who drives the screen, as this viewer sees it. */
export function displayDriver(
  controller: MachineDisplayController | null,
  viewerId: string,
): DisplayDriver {
  if (controller === null || controller.kind === "none") return "none";
  if (controller.kind === "agent") return "agent";
  return controller.viewerId === viewerId ? "you" : "other-viewer";
}

/** Pointer moves while nothing is pressed: only the latest one matters. */
export function coalescePointerMoves(
  events: ReadonlyArray<MachineDisplayInputEvent>,
): ReadonlyArray<MachineDisplayInputEvent> {
  return events.filter((event, index) => {
    const next = events[index + 1];
    return !(
      event.type === "pointer" &&
      next?.type === "pointer" &&
      event.buttons === next.buttons
    );
  });
}
