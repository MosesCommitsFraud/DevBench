import { MachineError } from "@devbench/contracts";
import * as Effect from "effect/Effect";

import * as MachineService from "../../../machine/MachineService.ts";
import * as McpClientInput from "../../McpClientInput.ts";
import * as McpInvocationContext from "../../McpInvocationContext.ts";
import * as McpToolAccess from "../../McpToolAccess.ts";
import {
  MachineActToolkit,
  MachineScreenshotToolkit,
  MachineStandardToolkit,
  type MachineToolkit,
} from "./tools.ts";

const DEFAULT_WAKE_WAIT_SECS = 180;
const DEFAULT_EXEC_TIMEOUT_SECS = 60;

const agent = McpInvocationContext.requireThreadMcpCapability("machines").pipe(
  Effect.map((scope): MachineService.MachineActor => ({
    kind: "agent",
    threadId: scope.thread.threadId,
  })),
  Effect.mapError(
    () =>
      new MachineError({
        kind: "permission-denied",
        reason:
          "No machine lets agents use it here. The user allows agents per machine in Settings > Machines; it applies when the agent session next starts.",
      }),
  ),
);

const APPROVAL_REFUSALS = {
  declined: "The user declined.",
  unconfirmed: "The user did not confirm this in DevBench.",
  unavailable:
    "This needs the user's approval, and this session cannot ask for it. Ask the user to do it in DevBench.",
  // Never read: the question itself is this call's answer.
  asked: "Waiting for the user's approval.",
} as const;

/** The user approves each shutdown, reboot and force-off an agent asks for. */
const confirmWithUser: MachineService.MachineConfirm = ({ state, question }) =>
  McpClientInput.askApproval({ key: "machine-power", state, message: question }).pipe(
    Effect.flatMap((answer) =>
      answer === "accepted"
        ? Effect.void
        : Effect.fail(new MachineError({ kind: "declined", reason: APPROVAL_REFUSALS[answer] })),
    ),
  );

const imageOf = (shot: MachineService.MachineScreenshot) => ({
  mimeType: "image/png" as const,
  data: Buffer.from(shot.png).toString("base64"),
  width: shot.width,
  height: shot.height,
});

const handlers = {
  machine_list: McpToolAccess.readsAsCaller((input) =>
    Effect.gen(function* () {
      const actor = yield* agent;
      const machines = yield* MachineService.MachineService;
      return yield* machines.list({ actor, refresh: input.refresh === true });
    }),
  ),
  machine_status: McpToolAccess.readsAsCaller((input) =>
    Effect.gen(function* () {
      const actor = yield* agent;
      const machines = yield* MachineService.MachineService;
      return yield* machines.status(input.machineId, actor);
    }),
  ),
  machine_wake: McpToolAccess.actsAsCaller((input) =>
    Effect.gen(function* () {
      const actor = yield* agent;
      const machines = yield* MachineService.MachineService;
      return yield* machines.wake(input.machineId, {
        actor,
        waitSecs: input.waitSecs ?? DEFAULT_WAKE_WAIT_SECS,
      });
    }),
  ),
  machine_power: McpToolAccess.actsAsCaller((input) =>
    Effect.gen(function* () {
      const actor = yield* agent;
      const machines = yield* MachineService.MachineService;
      yield* machines.power(input.machineId, {
        actor,
        action: input.action,
        confirm: confirmWithUser,
      });
      return { machineId: input.machineId, action: input.action };
    }),
  ),
  machine_exec: McpToolAccess.actsAsCaller((input) =>
    Effect.gen(function* () {
      const actor = yield* agent;
      const machines = yield* MachineService.MachineService;
      return yield* machines.exec(input.machineId, {
        actor,
        command: input.command,
        vm: input.vmId,
        cwd: input.cwd,
        timeoutSecs: input.timeoutSecs ?? DEFAULT_EXEC_TIMEOUT_SECS,
      });
    }),
  ),
  machine_read_file: McpToolAccess.readsAsCaller((input) =>
    Effect.gen(function* () {
      const actor = yield* agent;
      const machines = yield* MachineService.MachineService;
      return yield* machines.readFile(input.machineId, {
        actor,
        vm: input.vmId,
        path: input.path,
        offset: input.offset,
        limit: input.limit,
      });
    }),
  ),
  machine_write_file: McpToolAccess.actsAsCaller((input) =>
    Effect.gen(function* () {
      const actor = yield* agent;
      const machines = yield* MachineService.MachineService;
      return yield* machines.writeFile(input.machineId, {
        actor,
        vm: input.vmId,
        path: input.path,
        content: input.content,
        edits: input.edits,
      });
    }),
  ),
  vm_list: McpToolAccess.readsAsCaller((input) =>
    Effect.gen(function* () {
      const actor = yield* agent;
      const machines = yield* MachineService.MachineService;
      return yield* machines.vmList(input.machineId, actor);
    }),
  ),
  vm_action: McpToolAccess.actsAsCaller((input) =>
    Effect.gen(function* () {
      const actor = yield* agent;
      const machines = yield* MachineService.MachineService;
      return yield* machines.vmAction(input.machineId, input.vmId, {
        actor,
        action: input.action,
        confirm: confirmWithUser,
      });
    }),
  ),
  local_model_list: McpToolAccess.readsAsCaller((input) =>
    Effect.gen(function* () {
      const actor = yield* agent;
      const machines = yield* MachineService.MachineService;
      return yield* machines.localModels(input.machineId, actor);
    }),
  ),
  local_model_action: McpToolAccess.actsAsCaller((input) =>
    Effect.gen(function* () {
      const actor = yield* agent;
      const machines = yield* MachineService.MachineService;
      return yield* machines.localModelAction(input.machineId, input.modelId, {
        actor,
        action: input.action,
      });
    }),
  ),
  vm_screenshot: McpToolAccess.readsAsCaller((input) =>
    Effect.gen(function* () {
      const actor = yield* agent;
      const machines = yield* MachineService.MachineService;
      const shot = yield* machines.capture(input.machineId, input.vmId, actor);
      return {
        machineId: shot.machineId,
        ...(shot.vmId === undefined ? {} : { vmId: shot.vmId }),
        screenshot: imageOf(shot),
      };
    }),
  ),
  vm_act: McpToolAccess.actsAsCaller((input) =>
    Effect.gen(function* () {
      const actor = yield* agent;
      const machines = yield* MachineService.MachineService;
      const result = yield* machines.input(input.machineId, input.vmId, {
        actor,
        actions: input.actions,
        capture: input.screenshot ?? true,
      });
      return {
        machineId: result.machineId,
        ...(result.vmId === undefined ? {} : { vmId: result.vmId }),
        actions: result.actions,
        ...(result.screenshot === undefined ? {} : { screenshot: imageOf(result.screenshot) }),
      };
    }),
  ),
} satisfies McpToolAccess.Handlers<typeof MachineToolkit.tools>;

const { vm_screenshot, vm_act, ...standardHandlers } = handlers;

export const layerStandard = McpToolAccess.toLayer(MachineStandardToolkit, standardHandlers);

export const layerScreenshot = McpToolAccess.toLayer(MachineScreenshotToolkit, { vm_screenshot });

export const layerAct = McpToolAccess.toLayer(MachineActToolkit, { vm_act });
