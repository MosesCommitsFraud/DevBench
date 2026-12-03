import type { EnvironmentId } from "@devbench/contracts";
import { T, useGT } from "gt-react";
import { MonitorIcon } from "lucide-react";
import type { KeyboardEvent, PointerEvent, WheelEvent } from "react";

import { cn } from "../../lib/utils";
import { Button } from "../ui/button";
import { Spinner } from "../ui/spinner";
import { CTRL_ALT_DELETE, rfbButtons, screenPoint, wheelEvents } from "./machineDisplay.logic";
import { useMachineDisplay } from "./useMachineDisplay";

/**
 * A VM's screen, live. Anyone can watch; Take control forwards this view's mouse and keyboard
 * to the VM and keeps agents' input out until control is handed back.
 */
export function MachineDisplayView(props: {
  readonly environmentId: EnvironmentId;
  readonly machineId: string;
  readonly vmId: string | null;
  readonly label: string;
  readonly active: boolean;
  readonly className?: string;
  /** Room for controls the container lays over the toolbar, such as a dialog's close button. */
  readonly toolbarClassName?: string;
}) {
  const gt = useGT();
  const { canvasRef, screen, error, driver, loaded, send, takeControl, releaseControl } =
    useMachineDisplay({
      environmentId: props.environmentId,
      machineId: props.machineId,
      vmId: props.vmId,
      active: props.active,
    });
  const inControl = driver === "you";

  const pointAt = (event: PointerEvent<HTMLCanvasElement> | WheelEvent<HTMLCanvasElement>) => {
    const canvas = event.currentTarget;
    const bounds = canvas.getBoundingClientRect();
    return screenPoint(
      { x: event.clientX - bounds.left, y: event.clientY - bounds.top },
      { width: bounds.width, height: bounds.height },
      screen ?? { width: canvas.width, height: canvas.height },
    );
  };
  const pointer = (event: PointerEvent<HTMLCanvasElement>) => {
    if (!inControl) return;
    event.preventDefault();
    send([{ type: "pointer", ...pointAt(event), buttons: rfbButtons(event.buttons) }]);
  };
  const key = (event: KeyboardEvent<HTMLCanvasElement>, down: boolean) => {
    if (!inControl) return;
    event.preventDefault();
    send([{ type: "key", key: event.key, down }]);
  };

  const status =
    driver === "you"
      ? gt("You are in control")
      : driver === "agent"
        ? gt("An agent is using it")
        : driver === "other-viewer"
          ? gt("Controlled from another window")
          : null;

  return (
    <div className={cn("flex h-full min-h-0 flex-col", props.className)}>
      <div
        className={cn(
          "flex h-9 shrink-0 items-center gap-2 border-b border-border/60 px-3 text-xs",
          props.toolbarClassName,
        )}
      >
        <MonitorIcon className="size-3.5 shrink-0 text-muted-foreground" />
        <span className="min-w-0 flex-1 truncate">{props.label}</span>
        {status === null ? null : <span className="shrink-0 text-muted-foreground">{status}</span>}
        {inControl ? (
          <Button size="compact" variant="ghost-muted" onClick={() => send(CTRL_ALT_DELETE)}>
            <T>Ctrl+Alt+Del</T>
          </Button>
        ) : null}
        <Button
          size="compact"
          variant="outline"
          disabled={!loaded}
          onClick={inControl ? releaseControl : takeControl}
        >
          {inControl ? <T>Release control</T> : <T>Take control</T>}
        </Button>
      </div>
      <div className="relative flex min-h-0 flex-1 items-center justify-center overflow-hidden bg-black p-2">
        <canvas
          ref={canvasRef}
          width={0}
          height={0}
          tabIndex={inControl ? 0 : -1}
          aria-label={gt("Screen of {vm}", { vm: props.label })}
          className={cn(
            "max-h-full max-w-full outline-none",
            inControl && "ring-1 ring-primary/60",
            !loaded && "invisible",
          )}
          onPointerDown={(event) => {
            if (!inControl) return;
            event.currentTarget.focus();
            event.currentTarget.setPointerCapture(event.pointerId);
            pointer(event);
          }}
          onPointerMove={pointer}
          onPointerUp={pointer}
          onWheel={(event) => {
            if (!inControl) return;
            send(
              wheelEvents(pointAt(event), rfbButtons(event.buttons), {
                x: event.deltaX,
                y: event.deltaY,
              }),
            );
          }}
          onContextMenu={(event) => {
            if (inControl) event.preventDefault();
          }}
          onKeyDown={(event) => key(event, true)}
          onKeyUp={(event) => key(event, false)}
        />
        {error !== null ? (
          <p className="absolute inset-x-4 bottom-4 rounded-md bg-background/90 px-3 py-2 text-xs text-destructive">
            {error}
          </p>
        ) : null}
        {!loaded && error === null ? <Spinner size="sm" className="absolute" /> : null}
      </div>
    </div>
  );
}
