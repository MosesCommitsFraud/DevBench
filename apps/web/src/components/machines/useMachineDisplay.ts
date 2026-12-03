import type {
  EnvironmentId,
  MachineDisplayController,
  MachineDisplayInputEvent,
} from "@devbench/contracts";
import { runAtomCommand } from "@devbench/client-runtime/state/runtime";
import { RegistryContext } from "@effect/atom-react";
import { useContext, useEffect, useRef, useState } from "react";

import { randomUUID } from "../../lib/utils";
import { machineEnvironment } from "../../state/machines";
import { commandFailureMessage } from "./useMachines";
import {
  coalescePointerMoves,
  type DisplayDriver,
  displayDriver,
  type ScreenSize,
} from "./machineDisplay.logic";

/** Frames come at most this often; the server waits for a change, so a still screen costs little. */
const MIN_FRAME_INTERVAL_MS = 120;
// Each failure waits longer, up to the limit: VNC servers block a client that keeps failing.
const RETRY_AFTER_FAILURE_MS = 3000;
const MAX_RETRY_MS = 24_000;
const MAX_EVENTS_PER_SEND = 500;
const QUIET = { reportFailure: false, reportDefect: false } as const;

const pause = (ms: number, signal: AbortSignal) =>
  new Promise<void>((resolve) => {
    const timer = setTimeout(resolve, ms);
    signal.addEventListener(
      "abort",
      () => {
        clearTimeout(timer);
        resolve();
      },
      { once: true },
    );
  });

async function drawFrame(canvas: HTMLCanvasElement, base64: string) {
  const bytes = Uint8Array.from(atob(base64), (character) => character.charCodeAt(0));
  const bitmap = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
  if (canvas.width !== bitmap.width) canvas.width = bitmap.width;
  if (canvas.height !== bitmap.height) canvas.height = bitmap.height;
  canvas.getContext("2d")?.drawImage(bitmap, 0, 0);
  bitmap.close();
}

/**
 * A VM's screen drawn into `canvasRef` while `active`, who drives it, and input for the viewer
 * that took control. Each mounted viewer has its own id, so control belongs to one of them.
 */
export function useMachineDisplay(target: {
  readonly environmentId: EnvironmentId;
  readonly machineId: string;
  readonly vmId: string | null;
  readonly active: boolean;
}) {
  const { environmentId, machineId, active } = target;
  const vmId = target.vmId ?? undefined;
  const registry = useContext(RegistryContext);
  const [viewerId] = useState(randomUUID);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [controller, setController] = useState<MachineDisplayController | null>(null);
  const [screen, setScreen] = useState<ScreenSize | null>(null);
  const [error, setError] = useState<string | null>(null);
  const pending = useRef<Array<MachineDisplayInputEvent>>([]);
  const sending = useRef(false);
  const holding = useRef(false);

  // oxlint-disable-next-line devbench/no-unreasoned-state-sync -- long-polls the VM's screen on the server while shown, and hands control back on unmount.
  useEffect(() => {
    if (!active) return;
    const abort = new AbortController();
    const poll = async () => {
      let after: number | undefined;
      let retryMs = RETRY_AFTER_FAILURE_MS;
      while (!abort.signal.aborted) {
        const started = performance.now();
        const outcome = await runAtomCommand(
          registry,
          machineEnvironment.displayFrame,
          {
            environmentId,
            input: { machineId, vmId, viewerId, ...(after === undefined ? {} : { after }) },
          },
          { ...QUIET, signal: abort.signal },
        );
        if (abort.signal.aborted) return;
        if (outcome._tag === "Failure") {
          setError(commandFailureMessage(outcome));
          after = undefined;
          await pause(retryMs, abort.signal);
          retryMs = Math.min(retryMs * 2, MAX_RETRY_MS);
          continue;
        }
        const frame = outcome.value;
        retryMs = RETRY_AFTER_FAILURE_MS;
        setError(null);
        setController(frame.controller);
        setScreen(frame.screen);
        after = frame.seq;
        const canvas = canvasRef.current;
        if (frame.image !== null && canvas !== null) await drawFrame(canvas, frame.image.data);
        const elapsed = performance.now() - started;
        if (elapsed < MIN_FRAME_INTERVAL_MS) {
          await pause(MIN_FRAME_INTERVAL_MS - elapsed, abort.signal);
        }
      }
    };
    void poll();
    return () => {
      abort.abort();
      // A viewer that goes away hands control back instead of waiting for its lease to run out.
      if (holding.current) {
        holding.current = false;
        void runAtomCommand(
          registry,
          machineEnvironment.displayControl,
          { environmentId, input: { machineId, vmId, viewerId, take: false } },
          QUIET,
        );
      }
    };
  }, [registry, environmentId, machineId, vmId, viewerId, active]);

  const flush = () => {
    if (sending.current || pending.current.length === 0) return;
    const events = coalescePointerMoves(pending.current.splice(0)).slice(0, MAX_EVENTS_PER_SEND);
    sending.current = true;
    void runAtomCommand(
      registry,
      machineEnvironment.displayInput,
      { environmentId, input: { machineId, vmId, viewerId, events } },
      QUIET,
    ).then((outcome) => {
      sending.current = false;
      if (outcome._tag === "Failure") {
        pending.current = [];
        setError(commandFailureMessage(outcome));
        return;
      }
      flush();
    });
  };

  const driver: DisplayDriver = displayDriver(controller, viewerId);

  const send = (events: ReadonlyArray<MachineDisplayInputEvent>) => {
    if (driver !== "you") return;
    pending.current.push(...events);
    flush();
  };

  const setControl = async (take: boolean) => {
    const outcome = await runAtomCommand(
      registry,
      machineEnvironment.displayControl,
      { environmentId, input: { machineId, vmId, viewerId, take } },
      QUIET,
    );
    if (outcome._tag === "Failure") {
      setError(commandFailureMessage(outcome));
      return;
    }
    holding.current = take;
    if (!take) pending.current = [];
    setController(outcome.value.controller);
  };

  return {
    canvasRef,
    screen,
    error,
    driver,
    loaded: screen !== null,
    send,
    takeControl: () => void setControl(true),
    releaseControl: () => void setControl(false),
  };
}
